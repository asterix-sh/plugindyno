// DynoReverb: eight feedback combs in parallel, Freeverb's lengths without its damping, each comb's feedback set so
// it falls 60 dB in exactly one second. With no damping every frequency decays alike, so a decay measurement has
// an exact answer: an RT60 of 1.0 s, overall and in every band.

#include <juce_audio_processors/juce_audio_processors.h>

namespace
{
constexpr double decaySeconds = 1.0;
// Freeverb's comb lengths, in samples at 44.1 kHz.
constexpr std::array<int, 8> lengths { 1116, 1188, 1277, 1356, 1422, 1491, 1557, 1617 };

class Reverb final : public juce::AudioProcessor
{
public:
    Reverb()
        : AudioProcessor (BusesProperties()
                              .withInput ("Input", juce::AudioChannelSet::stereo(), true)
                              .withOutput ("Output", juce::AudioChannelSet::stereo(), true))
    {
    }

    const juce::String getName() const override { return JucePlugin_Name; }
    bool acceptsMidi() const override { return false; }
    bool producesMidi() const override { return false; }
    double getTailLengthSeconds() const override { return 2.0 * decaySeconds; }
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

    void prepareToPlay (double rate, int) override
    {
        for (size_t c = 0; c < lengths.size(); ++c)
        {
            const auto length = juce::roundToInt (lengths[c] * rate / 44100.0);
            // A comb's echo comes back every `length` samples, each time this much quieter: 60 dB a decaySeconds.
            gains[c] = std::pow (10.0, -3.0 * length / (decaySeconds * rate));
            for (auto& channel : lines)
                channel[c].assign ((size_t) length, 0.0);
        }
        reset();
    }

    void releaseResources() override {}

    void reset() override
    {
        for (auto& channel : lines)
            for (auto& line : channel)
                std::fill (line.begin(), line.end(), 0.0);
        positions = {};
    }

    void processBlock (juce::AudioBuffer<float>& buffer, juce::MidiBuffer&) override
    {
        for (int ch = 0; ch < std::min (buffer.getNumChannels(), 2); ++ch)
        {
            auto* d = buffer.getWritePointer (ch);
            auto& channel = lines[(size_t) ch];
            auto& position = positions[(size_t) ch];
            for (int i = 0; i < buffer.getNumSamples(); ++i)
            {
                const auto x = (double) d[i];
                double out = 0.0;
                for (size_t c = 0; c < channel.size(); ++c)
                {
                    auto& line = channel[c];
                    auto& at = position[c];
                    const auto y = line[at];
                    line[at] = x + gains[c] * y;
                    at = (at + 1) % line.size();
                    out += y;
                }
                d[i] = (float) (out / (double) lengths.size());
            }
        }
    }

private:
    std::array<double, lengths.size()> gains {};
    std::array<std::array<std::vector<double>, lengths.size()>, 2> lines;
    std::array<std::array<size_t, lengths.size()>, 2> positions {};
};
} // namespace

juce::AudioProcessor* JUCE_CALLTYPE createPluginFilter()
{
    return new Reverb();
}
