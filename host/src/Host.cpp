#include "Host.h"

#include <chrono>
#include <stdexcept>

#include <pluginterfaces/vst/ivstaudioprocessor.h>

#if JUCE_MAC
 #include <AudioToolbox/AudioToolbox.h>
#endif

namespace dyno
{
namespace
{
[[noreturn]] void fail (const juce::String& message)
{
    throw std::runtime_error (message.toStdString());
}

juce::String shortFormatName (const juce::String& juceName)
{
    if (juceName == "VST3")
        return "vst3";

    if (juceName == "AudioUnit")
        return "au";

    return juceName.toLowerCase();
}

juce::var object()
{
    return juce::var (new juce::DynamicObject());
}

// The latency the plugin itself reports now. JUCE's own copy lags: for a VST3 it is read before the plugin is
// switched on (when most set it) and corrected later through the plugin's message queue, which a busy machine can
// leave behind the next render. So ask the plugin, and fall back on JUCE's copy for formats with no way to.
int latencyOf (const juce::AudioPluginInstance& p)
{
    if (auto* vst3 = p.getVST3Client())
    {
        if (auto* component = vst3->getIComponentPtr())
        {
            Steinberg::Vst::IAudioProcessor* processor = nullptr;
            if (component->queryInterface (Steinberg::Vst::IAudioProcessor::iid, (void**) &processor) == Steinberg::kResultOk
                && processor != nullptr)
            {
                const auto samples = (int) processor->getLatencySamples();
                processor->release();
                return juce::jmax (0, samples);
            }
        }
    }

   #if JUCE_MAC
    if (auto* au = p.getAudioUnitClient())
    {
        Float64 seconds = 0;
        UInt32 size = sizeof (seconds);
        if (AudioUnitGetProperty (au->getAudioUnitHandle(), kAudioUnitProperty_Latency, kAudioUnitScope_Global, 0, &seconds, &size) == noErr)
            return juce::jmax (0, juce::roundToInt (seconds * p.getSampleRate()));
    }
   #endif

    return p.getLatencySamples();
}

// What a DAW does when its transport stops, which is all most do between playing: a VST3's processing turned off
// and on, which a plugin hears as its reset and nothing more. JUCE's own reset switches it off and on as well, which
// prepares it again and so hides a reset that forgets to clear. An Audio Unit's reset is already only that.
void stopAsADaw (juce::AudioPluginInstance& p)
{
    if (auto* vst3 = p.getVST3Client())
    {
        if (auto* component = vst3->getIComponentPtr())
        {
            Steinberg::Vst::IAudioProcessor* processor = nullptr;
            if (component->queryInterface (Steinberg::Vst::IAudioProcessor::iid, (void**) &processor) == Steinberg::kResultOk
                && processor != nullptr)
            {
                processor->setProcessing (false);
                processor->setProcessing (true);
                processor->release();
                return;
            }
        }
    }

    p.reset();
}

// Runs fn on the message thread and waits for it. The reader thread must never hold up the message thread
// while it waits, or a plugin that needs it during creation (AUv3) would deadlock.
template <typename Fn>
void onMessageThread (Fn&& fn)
{
    if (juce::MessageManager::getInstance()->isThisTheMessageThread())
    {
        fn();
        return;
    }

    juce::WaitableEvent done;
    juce::MessageManager::callAsync ([&]
    {
        fn();
        done.signal();
    });
    done.wait();
}

juce::var describeBus (const juce::AudioProcessor::Bus& bus, bool main)
{
    auto b = object();
    b.getDynamicObject()->setProperty ("name", bus.getName());
    b.getDynamicObject()->setProperty ("channels", bus.getNumberOfChannels());
    b.getDynamicObject()->setProperty ("layout", bus.getCurrentLayout().getDescription());
    b.getDynamicObject()->setProperty ("enabled", bus.isEnabled());
    b.getDynamicObject()->setProperty ("main", main);
    return b;
}

juce::var describeBuses (const juce::AudioProcessor& p, bool input)
{
    juce::Array<juce::var> buses;

    for (int i = 0; i < p.getBusCount (input); ++i)
        buses.add (describeBus (*p.getBus (input, i), i == 0));

    return buses;
}

bool nameMatches (const juce::String& candidate, const juce::String& wanted)
{
    // Audio Units name themselves "Manufacturer: Name".
    return candidate.equalsIgnoreCase (wanted)
        || candidate.fromLastOccurrenceOf (": ", false, false).equalsIgnoreCase (wanted);
}
} // namespace

juce::Optional<juce::AudioPlayHead::PositionInfo> Host::PlayHead::getPosition() const
{
    PositionInfo info;
    const auto seconds = (double) samples / sampleRate;
    info.setTimeInSamples (samples);
    info.setTimeInSeconds (seconds);
    info.setBpm (bpm);
    info.setTimeSignature (TimeSignature { 4, 4 });
    info.setPpqPosition (seconds * bpm / 60.0);
    info.setPpqPositionOfLastBarStart (std::floor (seconds * bpm / 240.0) * 4.0);
    info.setIsPlaying (true);
    return info;
}

namespace
{
// The plugin's own window. Closing it hides it; the plugin stays loaded.
struct EditorWindow final : juce::DocumentWindow
{
    EditorWindow (const juce::String& name, juce::AudioProcessorEditor* editor)
        : DocumentWindow (name, juce::Colours::black, DocumentWindow::closeButton)
    {
        setUsingNativeTitleBar (true);
        setContentOwned (editor, true);
        setResizable (editor->isResizable(), false);
        centreWithSize (getWidth(), getHeight());
    }

    void closeButtonPressed() override { setVisible (false); }
};
} // namespace

Host::Host (std::function<void (juce::var)> emitTo) : emit (std::move (emitTo))
{
    juce::addDefaultFormatsToManager (formats);
}

Host::~Host() = default;

void Host::unloadOnMessageThread()
{
    window.reset();

    if (instance != nullptr)
    {
        instance->removeListener (this);

        if (prepared)
            instance->releaseResources();
    }

    instance.reset();
    prepared = false;
}

void Host::audioProcessorParameterChanged (juce::AudioProcessor* p, int index, float value)
{
    if (setting)
        return;

    auto e = object();
    e.getDynamicObject()->setProperty ("event", "parameter");
    e.getDynamicObject()->setProperty ("index", index);
    e.getDynamicObject()->setProperty ("value", value);
    if (auto* param = p->getParameters()[index])
        e.getDynamicObject()->setProperty ("text", param->getText (value, 128));
    emit (e);
}

void Host::audioProcessorChanged (juce::AudioProcessor*, const ChangeDetails& details)
{
    if (! details.latencyChanged)
        return;

    auto e = object();
    e.getDynamicObject()->setProperty ("event", "latency");
    e.getDynamicObject()->setProperty ("latency", latencyOf (plugin()));
    emit (e);
}

juce::var Host::handle (const juce::String& command, const juce::var& request, const Audio& in, Audio& out)
{
    if (command == "hello")    return hello();
    if (command == "list")     return list (request);
    if (command == "load")     return load (request);
    if (command == "describe") return describe();
    if (command == "set")      return set (request);
    if (command == "programs") return programs();
    if (command == "program")  return program (request);
    if (command == "tempo")    return tempo (request);
    if (command == "prepare")  return prepare (request);
    if (command == "render")   return render (request, in, out);
    if (command == "reset")    return reset (request);
    if (command == "state")    return state();
    if (command == "restore")  return restore (request);
    if (command == "unload")   return unload();
    if (command == "open_editor")  return openEditor();
    if (command == "close_editor") return closeEditor();

    fail ("unknown command: " + command);
}

juce::var Host::hello()
{
    auto r = object();
    auto* o = r.getDynamicObject();
    o->setProperty ("name", "dyno-host");
    o->setProperty ("version", DYNO_HOST_VERSION);
    o->setProperty ("juce", juce::SystemStats::getJUCEVersion());

    juce::Array<juce::var> names;
    for (auto* f : formats.getFormats())
        names.add (shortFormatName (f->getName()));

    o->setProperty ("formats", names);
    return r;
}

juce::var Host::list (const juce::var& request)
{
    const auto only = request["format"].toString();
    juce::Array<juce::var> plugins;

    for (auto* f : formats.getFormats())
    {
        const auto shortName = shortFormatName (f->getName());

        if (only.isNotEmpty() && only != shortName)
            continue;

        for (const auto& id : f->searchPathsForPlugins (f->getDefaultLocationsToSearch(), true, false))
        {
            auto p = object();
            p.getDynamicObject()->setProperty ("format", shortName);
            p.getDynamicObject()->setProperty ("name", shortName == "vst3" ? juce::File (id).getFileNameWithoutExtension()
                                                                          : f->getNameOfPluginFromIdentifier (id));
            p.getDynamicObject()->setProperty ("id", id);
            plugins.add (p);
        }
    }

    auto r = object();
    r.getDynamicObject()->setProperty ("plugins", plugins);
    return r;
}

// "vst3:/path/To.vst3", "/path/To.vst3", "vst3:Name", "au:Name" or "au:aufx,Subt,Manu".
juce::String Host::resolve (const juce::String& plugin, juce::AudioPluginFormat*& format)
{
    auto kind = plugin.upToFirstOccurrenceOf (":", false, false).toLowerCase();
    auto rest = plugin.fromFirstOccurrenceOf (":", false, false);

    if (! plugin.contains (":") || juce::File::isAbsolutePath (plugin))
    {
        kind = plugin.endsWithIgnoreCase (".vst3") ? "vst3" : "";
        rest = plugin;
    }

    for (auto* f : formats.getFormats())
    {
        if (shortFormatName (f->getName()) != kind)
            continue;

        format = f;

        if (juce::File::isAbsolutePath (rest))
        {
            if (! juce::File (rest).exists())
                fail ("no plugin at " + rest);

            return rest;
        }

        for (const auto& id : f->searchPathsForPlugins (f->getDefaultLocationsToSearch(), true, false))
        {
            if (nameMatches (f->getNameOfPluginFromIdentifier (id), rest)
                || (kind == "vst3" && juce::File (id).getFileNameWithoutExtension().equalsIgnoreCase (rest))
                || (kind == "au" && id.endsWithIgnoreCase ("/" + rest)))
                return id;
        }

        fail ("no " + kind + " plugin named " + rest);
    }

    fail ("cannot tell the format of \"" + plugin + "\": write vst3:<name or path> or au:<name>");
}

// A rate and block size a plugin can be prepared at: a block of 0 would never get through a render.
static void checkRateAndBlock (double rate, int block)
{
    if (! (rate > 0.0))
        fail ("the sample rate must be above 0, not " + juce::String (rate));

    if (block < 1)
        fail ("the block size must be at least 1 sample, not " + juce::String (block));
}

juce::var Host::load (const juce::var& request)
{
    const auto wanted = request["plugin"].toString();
    const auto rate = request.hasProperty ("rate") ? (double) request["rate"] : 48000.0;
    const auto block = request.hasProperty ("block") ? (int) request["block"] : 512;
    checkRateAndBlock (rate, block);

    juce::AudioPluginFormat* format = nullptr;
    const auto id = resolve (wanted, format);

    juce::OwnedArray<juce::PluginDescription> types;
    onMessageThread ([&] { format->findAllTypesForFile (types, id); });

    if (types.isEmpty())
        fail ("the " + format->getName() + " at " + id + " holds no plugin it could read");

    auto* chosen = types.getFirst();
    const auto wantedName = wanted.fromFirstOccurrenceOf (":", false, false);

    for (auto* t : types)
        if (nameMatches (t->name, wantedName))
            chosen = t;

    if (instance != nullptr)
        onMessageThread ([this] { unloadOnMessageThread(); });

    juce::WaitableEvent created;
    juce::String error;

    juce::MessageManager::callAsync ([&]
    {
        formats.createPluginInstanceAsync (*chosen, rate, block,
                                           [&] (std::unique_ptr<juce::AudioPluginInstance> made, const juce::String& message)
                                           {
                                               instance = std::move (made);
                                               error = message;
                                               created.signal();
                                           });
    });

    created.wait();

    if (instance == nullptr)
        fail ("could not load " + chosen->name + ": " + (error.isNotEmpty() ? error : juce::String ("no reason given")));

    formatName = shortFormatName (format->getName());
    playHead.sampleRate = rate;
    instance->setPlayHead (&playHead);
    instance->addListener (this);
    prepared = false;

    return info();
}

juce::AudioPluginInstance& Host::plugin() const
{
    if (instance == nullptr)
        fail ("no plugin loaded");

    return *instance;
}

juce::var Host::info() const
{
    auto& p = plugin();
    const auto& d = p.getPluginDescription();

    auto r = object();
    auto* o = r.getDynamicObject();
    o->setProperty ("name", d.name);
    o->setProperty ("manufacturer", d.manufacturerName);
    o->setProperty ("version", d.version);
    o->setProperty ("format", formatName);
    o->setProperty ("id", d.fileOrIdentifier);
    o->setProperty ("category", d.category);
    o->setProperty ("inputs", describeBuses (p, true));
    o->setProperty ("outputs", describeBuses (p, false));
    o->setProperty ("latency", latencyOf (p));
    o->setProperty ("tail", p.getTailLengthSeconds());
    o->setProperty ("parameters", p.getParameters().size());
    return r;
}

juce::var Host::describe()
{
    auto& p = plugin();
    juce::Array<juce::var> params;

    for (auto* param : p.getParameters())
    {
        auto e = object();
        auto* o = e.getDynamicObject();
        const auto value = param->getValue();
        const auto def = param->getDefaultValue();

        o->setProperty ("index", param->getParameterIndex());

        if (auto* hosted = dynamic_cast<juce::HostedAudioProcessorParameter*> (param))
            o->setProperty ("id", hosted->getParameterID());

        o->setProperty ("name", param->getName (128));
        o->setProperty ("label", param->getLabel());
        o->setProperty ("value", value);
        o->setProperty ("text", param->getText (value, 128));
        o->setProperty ("default", def);
        o->setProperty ("default_text", param->getText (def, 128));
        o->setProperty ("steps", param->getNumSteps());
        o->setProperty ("discrete", param->isDiscrete());
        o->setProperty ("boolean", param->isBoolean());
        o->setProperty ("automatable", param->isAutomatable());
        o->setProperty ("bypass", param == p.getBypassParameter());

        if (param->isDiscrete() && param->getNumSteps() <= 64)
        {
            juce::Array<juce::var> strings;
            for (const auto& s : param->getAllValueStrings())
                strings.add (s);

            if (! strings.isEmpty())
                o->setProperty ("values", strings);
        }

        params.add (e);
    }

    auto r = info();
    r.getDynamicObject()->setProperty ("parameters", params);
    return r;
}

// A number is an index, as describe lists them; text is the format's id, then the name. A VST3's or an Audio Unit's
// ids are numbers too, and one may be another parameter's index.
juce::AudioProcessorParameter& Host::findParameter (const juce::var& key) const
{
    const auto& params = plugin().getParameters();

    if (key.isInt() || key.isInt64())
    {
        if (auto* param = params[(int) key])
            return *param;

        fail ("no parameter at index " + key.toString());
    }

    const auto wanted = key.toString();

    for (auto* param : params)
        if (auto* hosted = dynamic_cast<juce::HostedAudioProcessorParameter*> (param))
            if (hosted->getParameterID() == wanted)
                return *param;

    for (auto* param : params)
        if (param->getName (128).equalsIgnoreCase (wanted))
            return *param;

    fail ("no parameter called " + wanted);
}

// The texts of a parameter's steps, when it has a few. JUCE lists them for an Audio Unit but not for a VST3.
static juce::StringArray stepTexts (juce::AudioProcessorParameter& param)
{
    auto texts = param.getAllValueStrings();
    const auto steps = param.getNumSteps();

    if (texts.isEmpty() && param.isDiscrete() && steps > 1 && steps <= 64)
        for (int i = 0; i < steps; ++i)
            texts.add (param.getText ((float) i / (float) (steps - 1), 128));

    return texts;
}

// A parameter's value, 0 to 1, for its own text. Apple's Audio Units without value strings answer getValueForText with
// the plain number ("48" for 48 samples), not 0 to 1: then the value is found whose own text says that number,
// assuming its text grows (or shrinks) steadily along its range.
static float valueForText (juce::AudioProcessorParameter& param, const juce::String& text)
{
    const auto value = param.getValueForText (text);
    const auto at = [&param] (float v) { return param.getText (v, 128).getDoubleValue(); };
    const auto wanted = text.getDoubleValue();
    const auto readsBack = [&] (float v)
    {
        const auto shown = param.getText (v, 128);
        return shown.equalsIgnoreCase (text)
               || (text.containsAnyOf ("0123456789")
                   && std::abs (shown.getDoubleValue() - wanted) <= 1.0e-3 * juce::jmax (1.0, std::abs (wanted)));
    };

    // Words are taken only as the parameter itself writes them: a plugin maps a word it does not know to a value of
    // its own (most often the first choice), so a misspelt one would be measured as something else.
    if (! text.containsAnyOf ("0123456789"))
    {
        if (value >= 0.0f && value <= 1.0f && readsBack (value))
            return value;

        // Its own words in another case ("fast" for "Fast"), found along its steps.
        const auto known = stepTexts (param);

        for (int i = 0; i < known.size(); ++i)
        {
            const auto step = known.size() > 1 ? (float) i / (float) (known.size() - 1) : 0.0f;

            if (known[i].equalsIgnoreCase (text) && readsBack (step))
                return step;
        }

        fail (param.getName (128) + " does not take \"" + text + "\""
              + (known.isEmpty() ? juce::String() : ": it takes " + known.joinIntoString (", ")));
    }

    // An Audio Unit's plain number can fall inside 0 to 1 too ("1" for a term that goes up to 20): kept only when
    // its own text reads back as asked.
    if (value >= 0.0f && value <= 1.0f && readsBack (value))
        return value;

    const auto rising = at (1.0f) >= at (0.0f);

    // Out of its range: refused, not the clamped value the plugin's own reading gives, which would be measured as if
    // asked for.
    if (wanted < juce::jmin (at (0.0f), at (1.0f)) || wanted > juce::jmax (at (0.0f), at (1.0f)))
        fail (param.getName (128) + " goes from " + param.getText (0.0f, 128) + " to " + param.getText (1.0f, 128) + ", not " + text);

    // The values whose text reads `wanted` are a run (an integer's text covers half a step either side of it): its
    // first value, then its last, and the middle of the two.
    const auto edge = [&] (bool past)
    {
        auto lo = 0.0f, hi = 1.0f;

        for (int step = 0; step < 40; ++step)
        {
            const auto middle = 0.5f * (lo + hi);
            const auto shown = at (middle);
            const auto below = past ? (rising ? shown <= wanted : shown >= wanted) : (rising ? shown < wanted : shown > wanted);
            (below ? lo : hi) = middle;
        }

        return 0.5f * (lo + hi);
    };

    return 0.5f * (edge (false) + edge (true));
}

juce::var Host::set (const juce::var& request)
{
    auto& param = findParameter (request["param"]);
    float value = 0.0f;

    if (request.hasProperty ("text"))
        value = valueForText (param, request["text"].toString());
    else if (request.hasProperty ("value"))
        value = (float) (double) request["value"];
    else
        fail ("set needs a text or a value");

    if (! (value >= 0.0f && value <= 1.0f))
        fail ("value out of 0 to 1: " + juce::String (value));

    setting = true;
    param.beginChangeGesture();
    param.setValueNotifyingHost (value);
    param.endChangeGesture();
    setting = false;

    auto r = object();
    auto* o = r.getDynamicObject();
    o->setProperty ("index", param.getParameterIndex());
    o->setProperty ("name", param.getName (128));
    o->setProperty ("value", param.getValue());
    o->setProperty ("text", param.getText (param.getValue(), 128));
    return r;
}

// The plugin's own programs, its factory presets as a host lists them. A plugin with one program and no name for it
// has none to choose from.
juce::var Host::programs()
{
    auto& p = plugin();
    juce::Array<juce::var> names;

    for (int i = 0; i < p.getNumPrograms(); ++i)
        names.add (p.getProgramName (i));

    if (names.size() == 1 && names[0].toString().isEmpty())
        names.clear();

    auto r = object();
    r.getDynamicObject()->setProperty ("programs", names);
    r.getDynamicObject()->setProperty ("current", names.isEmpty() ? -1 : p.getCurrentProgram());
    return r;
}

// Chooses a program by its name (in any case) or its index. Hosts change programs on the message thread, and a
// plugin moving its parameters to a program's may expect to be there.
juce::var Host::program (const juce::var& request)
{
    auto& p = plugin();
    const auto listed = programs()["programs"];
    const auto count = listed.size();
    int index = -1;

    if (request["name"].isString())
    {
        for (int i = 0; i < count; ++i)
            if (listed[i].toString().equalsIgnoreCase (request["name"].toString()))
                index = i;

        if (index < 0)
        {
            juce::StringArray names;
            for (int i = 0; i < count; ++i)
                names.add (listed[i].toString());

            fail (p.getName() + " has no program called \"" + request["name"].toString() + "\""
                  + (names.isEmpty() ? juce::String (": it has none") : ": it has " + names.joinIntoString (", ")));
        }
    }
    else if (request["index"].isInt() || request["index"].isInt64())
    {
        index = (int) request["index"];

        if (! juce::isPositiveAndBelow (index, count))
            fail (p.getName() + " has " + juce::String (count) + " programs, so none at index " + juce::String (index));
    }
    else
    {
        fail ("program needs a name or an index");
    }

    setting = true;
    onMessageThread ([&] { p.setCurrentProgram (index); });
    setting = false;

    auto r = object();
    r.getDynamicObject()->setProperty ("index", index);
    r.getDynamicObject()->setProperty ("name", listed[index]);
    return r;
}

// The tempo the play head reports from now on, for plugins that follow the host's (a delay in note values).
juce::var Host::tempo (const juce::var& request)
{
    const auto bpm = (double) request["bpm"];

    if (! (bpm > 0.0 && bpm <= 999.0))
        fail ("the tempo must be above 0 and at most 999 bpm, not " + request["bpm"].toString());

    playHead.bpm = bpm;
    return object();
}

juce::var Host::prepare (const juce::var& request)
{
    auto& p = plugin();
    const auto rate = request.hasProperty ("rate") ? (double) request["rate"] : 48000.0;
    const auto block = request.hasProperty ("block") ? (int) request["block"] : 512;
    const auto channels = request.hasProperty ("channels") ? (int) request["channels"] : 2;
    const auto realtime = (bool) request["realtime"];
    checkRateAndBlock (rate, block);

    if (prepared)
        p.releaseResources();

    const auto set = channels == 1 ? juce::AudioChannelSet::mono() : juce::AudioChannelSet::stereo();

    // Main buses at the width asked for and every other bus off; failing that (an Audio Unit often cannot turn
    // a sidechain off), only the main buses. A bus left on is fed silence.
    const auto layoutFor = [&] (bool othersOff)
    {
        auto layout = p.getBusesLayout();

        for (auto* buses : { &layout.inputBuses, &layout.outputBuses })
            for (int i = 0; i < buses->size(); ++i)
                if (i == 0 || othersOff)
                    buses->getReference (i) = i == 0 ? set : juce::AudioChannelSet::disabled();

        return layout;
    };

    const auto layoutTaken = p.setBusesLayout (layoutFor (true)) || p.setBusesLayout (layoutFor (false));

    p.setNonRealtime (! realtime);
    p.setRateAndBufferSizeDetails (rate, block);
    p.prepareToPlay (rate, block);

    prepared = true;
    blockSize = block;
    playHead.sampleRate = rate;
    playHead.samples = 0;

    auto r = info();
    r.getDynamicObject()->setProperty ("layout_taken", layoutTaken);
    r.getDynamicObject()->setProperty ("rate", rate);
    r.getDynamicObject()->setProperty ("block", block);
    return r;
}

juce::var Host::render (const juce::var& request, const Audio& in, Audio& out)
{
    auto& p = plugin();

    if (! prepared)
        fail ("render before prepare");

    if (in.channels < 1 || in.frames < 1)
        fail ("render needs audio");

    const auto block = request.hasProperty ("block") ? juce::jlimit (1, blockSize, (int) request["block"]) : blockSize;
    const auto mainIn = p.getMainBusNumInputChannels();
    const auto mainOut = p.getMainBusNumOutputChannels();
    const auto width = juce::jmax (p.getTotalNumInputChannels(), p.getTotalNumOutputChannels(), 1);

    out.channels = mainOut;
    out.frames = in.frames;
    out.samples.assign ((size_t) mainOut * (size_t) in.frames, 0.0f);

    juce::AudioBuffer<float> buffer (width, block);
    juce::MidiBuffer midi;
    const auto timed = (bool) request["timings"];
    // As a host's bypass: a VST3 hears it as its bypass parameter, and is expected to keep its latency.
    const auto bypassed = (bool) request["bypassed"];
    juce::Array<juce::var> timings;
    const auto started = juce::Time::getMillisecondCounterHiRes();

    for (int start = 0; start < in.frames; start += block)
    {
        const auto n = juce::jmin (block, in.frames - start);
        buffer.setSize (width, n, false, false, true);
        buffer.clear();
        midi.clear();

        for (int ch = 0; ch < mainIn; ++ch)
            buffer.copyFrom (ch, 0, in.samples.data() + (size_t) (ch % in.channels) * (size_t) in.frames + (size_t) start, n);

        const auto blockStarted = std::chrono::steady_clock::now();
        if (bypassed)
            p.processBlockBypassed (buffer, midi);
        else
            p.processBlock (buffer, midi);

        if (timed)
            timings.add (std::chrono::duration<double, std::micro> (std::chrono::steady_clock::now() - blockStarted).count());

        playHead.samples += n;

        for (int ch = 0; ch < mainOut; ++ch)
            std::copy_n (buffer.getReadPointer (ch), n, out.samples.data() + (size_t) ch * (size_t) in.frames + (size_t) start);
    }

    auto r = object();
    auto* o = r.getDynamicObject();
    o->setProperty ("latency", latencyOf (p));
    o->setProperty ("block", block);
    o->setProperty ("ms", juce::Time::getMillisecondCounterHiRes() - started);

    if (timed)
        o->setProperty ("timings", timings);

    return r;
}

juce::var Host::reset (const juce::var& request)
{
    if ((bool) request["stop"])
        stopAsADaw (plugin());
    else
        plugin().reset();

    playHead.samples = 0;
    return object();
}

// The plugin's saved state, as a host keeps it in a project, in base64.
juce::var Host::state()
{
    juce::MemoryBlock data;
    plugin().getStateInformation (data);
    auto r = object();
    r.getDynamicObject()->setProperty ("state", data.toBase64Encoding());
    return r;
}

// Gives the plugin a saved state back, as a host does when it opens a project.
juce::var Host::restore (const juce::var& request)
{
    juce::MemoryBlock data;

    if (! data.fromBase64Encoding (request["state"].toString()))
        fail ("restore needs a state in base64, as state gives it");

    plugin().setStateInformation (data.getData(), (int) data.getSize());
    return object();
}

juce::var Host::unload()
{
    onMessageThread ([this] { unloadOnMessageThread(); });
    return object();
}

juce::var Host::openEditor()
{
    auto& p = plugin();

    if (! p.hasEditor())
        fail (p.getName() + " has no window of its own");

    juce::String error;
    onMessageThread ([&]
    {
        if (window == nullptr)
        {
            auto* editor = p.createEditorAndMakeActive();

            if (editor == nullptr)
            {
                error = p.getName() + " did not make its window";
                return;
            }

            window = std::make_unique<EditorWindow> (p.getName(), editor);
        }

        juce::Process::setDockIconVisible (true);
        juce::Process::makeForegroundProcess();
        window->setVisible (true);
        window->toFront (true);
    });

    if (error.isNotEmpty())
        fail (error);

    return object();
}

juce::var Host::closeEditor()
{
    onMessageThread ([this] { window.reset(); });
    return object();
}

} // namespace dyno
