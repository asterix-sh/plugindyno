#pragma once

#include <juce_audio_processors_headless/juce_audio_processors_headless.h>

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
// message thread, as formats expect.
class Host
{
public:
    Host();
    ~Host();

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
    juce::var prepare (const juce::var& request);
    juce::var render (const juce::var& request, const Audio& in, Audio& out);
    juce::var reset();
    juce::var unload();

    juce::var info() const;
    juce::AudioPluginInstance& plugin() const;
    juce::AudioProcessorParameter& findParameter (const juce::var& key) const;
    juce::String resolve (const juce::String& plugin, juce::AudioPluginFormat*& format);

    juce::AudioPluginFormatManager formats;
    std::unique_ptr<juce::AudioPluginInstance> instance;
    juce::String formatName;
    PlayHead playHead;
    bool prepared = false;
    int blockSize = 0;
};

} // namespace dyno
