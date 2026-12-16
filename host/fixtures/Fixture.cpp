// One small effect built eight ways (DYNO_FIXTURE_KIND), so the host and the measurements are tested on plugins
// whose right answer is known:
//   0 gain   output = input times the gain in dB; at 0 dB the output is the input, bit for bit
//   1 delay  delays by 64 samples and reports 64 samples of latency
//   2 liar   delays by 64 samples and reports none
//   3 crash  crashes on its first block
//   4 hang   never returns from its first block
//   5 comp   a plain compressor: peak detector, threshold -24 dB, ratio 4:1, attack 1 ms, release 80 ms
//   6 faulty the same with the two faults a level step shows and a faceplate hides: its gain reduction rings
//            (overshooting the attack), and its release first digs deeper before letting go
//   7 programs the gain with three factory programs that set it: Unity (0 dB), Half (-6.02 dB) and Quarter (-12.04 dB)
//
// Each has a Gain in dB and a Mode, Plain or Fast, that changes nothing: a choice for setting parameters by text, and
// an id for setting them by index (see the Mode parameter).

#include <juce_audio_processors/juce_audio_processors.h>

namespace
{
constexpr int delaySamples = 64;
constexpr bool isCompressor = DYNO_FIXTURE_KIND == 5 || DYNO_FIXTURE_KIND == 6;
constexpr bool hasPrograms = DYNO_FIXTURE_KIND == 7;

struct Program
{
    const char* name;
    float gain;
};

constexpr std::array<Program, 3> programs { { { "Unity", 0.0f }, { "Half", -6.0206f }, { "Quarter", -12.0412f } } };

// The gain reduction, in dB above zero, of the two compressors.
class Compressor
{
public:
    void prepare (double rate)
    {
        dt = 1.0 / rate;
        peakFall = std::exp (-1.0 / (0.010 * rate));
        attackCoef = 1.0 - std::exp (-dt / 0.001);
        releaseCoef = 1.0 - std::exp (-dt / 0.080);
        reset();
    }

    void reset()
    {
        peak = reduction = ringing = ringingSpeed = held = sinceRelease = 0.0;
        releasing = false;
    }

    double next (double level)
    {
        constexpr double threshold = -24.0, ratio = 4.0;

        peak = level > peak ? level : peak * peakFall;
        const auto over = juce::Decibels::gainToDecibels (peak, -200.0) - threshold;
        const auto target = over > 0.0 ? over * (1.0 - 1.0 / ratio) : 0.0;
        reduction += (target - reduction) * (target > reduction ? attackCoef : releaseCoef);

        if constexpr (DYNO_FIXTURE_KIND == 5)
            return reduction;

        // Fault one: the reduction goes through a lightly damped filter, so it swings past where it settles.
        constexpr double w = juce::MathConstants<double>::twoPi * 60.0, damping = 0.3;
        ringingSpeed += (w * w * (reduction - ringing) - 2.0 * damping * w * ringingSpeed) * dt;
        ringing += ringingSpeed * dt;

        // Fault two: as the level falls away, the release first pushes the reduction further down.
        if (! releasing && reduction - target > 3.0)
        {
            releasing = true;
            held = reduction;
            sinceRelease = 0.0;
        }
        else if (releasing && reduction < 0.5)
        {
            releasing = false;
        }

        double dip = 0.0;
        if (releasing)
        {
            constexpr double tau = 0.015, depth = 0.5;
            sinceRelease += dt;
            dip = depth * held * (sinceRelease / tau) * std::exp (1.0 - sinceRelease / tau);
        }

        return ringing + dip;
    }

private:
    double dt = 1.0 / 48000.0, peakFall = 0.0, attackCoef = 0.0, releaseCoef = 0.0;
    double peak = 0.0, reduction = 0.0, ringing = 0.0, ringingSpeed = 0.0, held = 0.0, sinceRelease = 0.0;
    bool releasing = false;
};

class Fixture final : public juce::AudioProcessor
{
public:
    Fixture()
        : AudioProcessor (BusesProperties()
                              .withInput ("Input", juce::AudioChannelSet::stereo(), true)
                              .withOutput ("Output", juce::AudioChannelSet::stereo(), true))
    {
        addParameter (gain = new juce::AudioParameterFloat (juce::ParameterID { "gain", 1 }, "Gain",
                                                            juce::NormalisableRange<float> (-24.0f, 24.0f, 0.01f), 0.0f,
                                                            juce::AudioParameterFloatAttributes().withLabel ("dB")));

        // A VST3 parameter's id is a hash of its JUCE id, and this one hashes to 0: the Gain's index, so a host that
        // took an index for an id would move the Mode.
        addParameter (new juce::AudioParameterChoice (juce::ParameterID { "zsjpxah", 1 }, "Mode",
                                                      juce::StringArray { "Plain", "Fast" }, 0));
    }

    const juce::String getName() const override { return JucePlugin_Name; }
    bool acceptsMidi() const override { return false; }
    bool producesMidi() const override { return false; }
    double getTailLengthSeconds() const override { return 0.0; }
    int getNumPrograms() override { return hasPrograms ? (int) programs.size() : 1; }
    int getCurrentProgram() override { return program; }

    void setCurrentProgram (int index) override
    {
        if (! hasPrograms || ! juce::isPositiveAndBelow (index, (int) programs.size()))
            return;

        program = index;
        gain->setValueNotifyingHost (gain->convertTo0to1 (programs[(size_t) index].gain));
    }

    const juce::String getProgramName (int index) override
    {
        return hasPrograms && juce::isPositiveAndBelow (index, (int) programs.size()) ? juce::String (programs[(size_t) index].name)
                                                                                      : juce::String();
    }

    void changeProgramName (int, const juce::String&) override {}
    bool hasEditor() const override { return false; }
    juce::AudioProcessorEditor* createEditor() override { return nullptr; }

    bool isBusesLayoutSupported (const BusesLayout& layouts) const override
    {
        const auto out = layouts.getMainOutputChannelSet();
        return (out == juce::AudioChannelSet::mono() || out == juce::AudioChannelSet::stereo())
            && layouts.getMainInputChannelSet() == out;
    }

    void prepareToPlay (double rate, int) override
    {
        compressor.prepare (rate);
        line.setSize (getTotalNumOutputChannels(), delaySamples);
        line.clear();
        writeIndex = 0;
        setLatencySamples (DYNO_FIXTURE_KIND == 1 ? delaySamples : 0);
    }

    void releaseResources() override {}

    void reset() override
    {
        compressor.reset();
        line.clear();
        writeIndex = 0;
    }

    void processBlock (juce::AudioBuffer<float>& buffer, juce::MidiBuffer&) override
    {
        if constexpr (DYNO_FIXTURE_KIND == 3)
        {
            volatile int* nowhere = nullptr;
            *nowhere = 1;
        }

        if constexpr (DYNO_FIXTURE_KIND == 4)
        {
            for (volatile bool spinning = true; spinning;)
                juce::Thread::sleep (10);
        }

        const auto g = juce::Decibels::decibelsToGain (gain->get(), -1000.0f);

        if constexpr (DYNO_FIXTURE_KIND == 1 || DYNO_FIXTURE_KIND == 2)
        {
            for (int i = 0; i < buffer.getNumSamples(); ++i)
            {
                for (int ch = 0; ch < buffer.getNumChannels(); ++ch)
                {
                    auto* d = line.getWritePointer (ch);
                    const auto out = d[writeIndex];
                    d[writeIndex] = buffer.getSample (ch, i);
                    buffer.setSample (ch, i, out);
                }

                writeIndex = (writeIndex + 1) % delaySamples;
            }
        }

        if constexpr (isCompressor)
        {
            for (int i = 0; i < buffer.getNumSamples(); ++i)
            {
                float level = 0.0f;
                for (int ch = 0; ch < buffer.getNumChannels(); ++ch)
                    level = std::max (level, std::abs (buffer.getSample (ch, i)));

                const auto reduction = (float) compressor.next (level);
                for (int ch = 0; ch < buffer.getNumChannels(); ++ch)
                    buffer.setSample (ch, i, buffer.getSample (ch, i) * juce::Decibels::decibelsToGain (-reduction));
            }
        }

        if (g != 1.0f)
            buffer.applyGain (g);
    }

    void getStateInformation (juce::MemoryBlock& dest) override
    {
        juce::MemoryOutputStream (dest, false).writeFloat (gain->get());
    }

    void setStateInformation (const void* data, int size) override
    {
        if (size >= 4)
            *gain = juce::MemoryInputStream (data, (size_t) size, false).readFloat();
    }

private:
    juce::AudioParameterFloat* gain = nullptr;
    juce::AudioBuffer<float> line;
    Compressor compressor;
    int writeIndex = 0;
    int program = 0;
};
} // namespace

juce::AudioProcessor* JUCE_CALLTYPE createPluginFilter()
{
    return new Fixture();
}
