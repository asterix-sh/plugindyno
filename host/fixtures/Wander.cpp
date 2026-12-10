// DynoWander: a delay that swings, as a tape or a worn radio's wander does: 64 samples at 48 kHz (1.333 ms at any
// rate), moving 8 samples either way at 0.7 Hz, read between samples by straight lines. It reports its centre as its
// latency, which a measurement must find inside the swing it hears.

#include <juce_audio_processors/juce_audio_processors.h>

namespace
{
constexpr double centreMs = 64.0 / 48.0;
constexpr double depthMs = 8.0 / 48.0;
constexpr double swingHz = 0.7;

class Wander final : public juce::AudioProcessor
{
public:
    Wander()
        : AudioProcessor (BusesProperties()
                              .withInput ("Input", juce::AudioChannelSet::stereo(), true)
                              .withOutput ("Output", juce::AudioChannelSet::stereo(), true))
    {
    }

    const juce::String getName() const override { return JucePlugin_Name; }
    bool acceptsMidi() const override { return false; }
    bool producesMidi() const override { return false; }
    double getTailLengthSeconds() const override { return 0.0; }
    int getNumPrograms() override { return 1; }
    int getCurrentProgram() override { return 0; }
    void setCurrentProgram (int) override {}
    const juce::String getProgramName (int) override { return {}; }
    void changeProgramName (int, const juce::String&) override {}
    bool hasEditor() const override { return false; }
    juce::AudioProcessorEditor* createEditor() override { return nullptr; }
    void getStateInformation (juce::MemoryBlock&) override {}
    void setStateInformation (const void*, int) override {}

    bool isBusesLayoutSupported (const BusesLayout& layouts) const override
    {
        const auto out = layouts.getMainOutputChannelSet();
        return (out == juce::AudioChannelSet::mono() || out == juce::AudioChannelSet::stereo())
            && layouts.getMainInputChannelSet() == out;
    }

    void prepareToPlay (double newRate, int) override
    {
        rate = newRate;
        centre = centreMs * rate / 1000.0;
        depth = depthMs * rate / 1000.0;
        const auto longest = (size_t) std::ceil (centre + depth) + 2;
        for (auto& line : lines)
            line.assign (longest, 0.0);
        setLatencySamples (juce::roundToInt (centre));
        reset();
    }

    void releaseResources() override {}

    void reset() override
    {
        for (auto& line : lines)
            std::fill (line.begin(), line.end(), 0.0);
        written = 0;
        phase = 0.0;
    }

    void processBlock (juce::AudioBuffer<float>& buffer, juce::MidiBuffer&) override
    {
        const auto channels = std::min (buffer.getNumChannels(), 2);
        const auto size = lines[0].size();
        for (int i = 0; i < buffer.getNumSamples(); ++i)
        {
            const auto delay = centre + depth * std::sin (juce::MathConstants<double>::twoPi * phase);
            phase = std::fmod (phase + swingHz / rate, 1.0);
            const auto whole = (size_t) delay;
            const auto part = delay - (double) whole;
            for (int ch = 0; ch < channels; ++ch)
            {
                auto& line = lines[(size_t) ch];
                line[written % size] = (double) buffer.getSample (ch, i);
                const auto at = [&] (size_t back) { return line[(written + size - back) % size]; };
                buffer.setSample (ch, i, (float) (at (whole) * (1.0 - part) + at (whole + 1) * part));
            }
            ++written;
        }
    }

private:
    double rate = 48000.0, centre = 64.0, depth = 8.0, phase = 0.0;
    size_t written = 0;
    std::array<std::vector<double>, 2> lines;
};
} // namespace

juce::AudioProcessor* JUCE_CALLTYPE createPluginFilter()
{
    return new Wander();
}
