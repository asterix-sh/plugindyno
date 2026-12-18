#pragma once

#include <juce_audio_processors/juce_audio_processors.h>

#include <atomic>
#include <functional>
#include <memory>
#include <vector>

namespace dyno
{

// Audio crossing the pipe: planar 32-bit floats, one channel after another.
struct Audio
{
    int channels = 0;
    int frames = 0;
    std::vector<float> samples;
};

// One plugin, loaded, configured and run on request. Every command but loading and unloading runs on the
// thread that reads the pipe, which stands in for a host's audio thread; the plugin is made and destroyed on the
// message thread, as formats expect, and so is its window. What the plugin changes by itself (a parameter moved in
// its window, its latency) goes out through `emit` as an event.
class Host : private juce::AudioProcessorListener
{
public:
    explicit Host (std::function<void (juce::var)> emit);
    ~Host() override;

    // Answers one command. Throws std::runtime_error with a message for the caller when it cannot.
    juce::var handle (const juce::String& command, const juce::var& request, const Audio& in, Audio& out);

    // Destroys the plugin. Call on the message thread.
    void unloadOnMessageThread();

private:
    struct PlayHead final : juce::AudioPlayHead
    {
        juce::Optional<PositionInfo> getPosition() const override;

        double sampleRate = 48000.0;
        double bpm = 120.0;
        juce::int64 samples = 0;
    };

    juce::var hello();
    juce::var list (const juce::var& request);
    juce::var load (const juce::var& request);
    juce::var describe();
    juce::var set (const juce::var& request);
    juce::var programs();
    juce::var program (const juce::var& request);
    juce::var tempo (const juce::var& request);
    juce::var prepare (const juce::var& request);
    juce::var render (const juce::var& request, const Audio& in, Audio& out);
    juce::var reset (const juce::var& request);
    juce::var state();
    juce::var restore (const juce::var& request);
    juce::var unload();
    juce::var openEditor();
    juce::var closeEditor();

    void audioProcessorParameterChanged (juce::AudioProcessor*, int index, float value) override;
    void audioProcessorChanged (juce::AudioProcessor*, const ChangeDetails&) override;

    juce::var info() const;
    juce::AudioPluginInstance& plugin() const;
    juce::AudioProcessorParameter& findParameter (const juce::var& key) const;
    juce::String resolve (const juce::String& plugin, juce::AudioPluginFormat*& format);

    std::function<void (juce::var)> emit;
    juce::AudioPluginFormatManager formats;
    std::unique_ptr<juce::AudioPluginInstance> instance;
    std::unique_ptr<juce::DocumentWindow> window;
    // While the helper sets a parameter itself, the plugin's echo of it is not news.
    std::atomic<bool> setting { false };
    juce::String formatName;
    PlayHead playHead;
    bool prepared = false;
    int blockSize = 0;
};

} // namespace dyno
