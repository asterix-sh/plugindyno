// DynoQuadratic: y = x + a x^2 with a = 0.1, the square term's DC taken off by a one-pole high-pass at 10 Hz. A sine
// of peak A gives a second harmonic of a A^2 / 2 and nothing else, so its level against the fundamental is
// 20 log10 (a A / 2) exactly: -32.04 dBc at -6 dBFS. The high-pass moves that by under a thousandth of a dB at 1 kHz.

#include <juce_audio_processors/juce_audio_processors.h>

namespace
{
constexpr double a = 0.1;

class Quadratic final : public juce::AudioProcessor
{
public:
    Quadratic()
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

    bool isBusesLayoutSupported (const BusesLayout& layouts) const override
    {
        const auto out = layouts.getMainOutputChannelSet();
        return (out == juce::AudioChannelSet::mono() || out == juce::AudioChannelSet::stereo())
            && layouts.getMainInputChannelSet() == out;
    }

    void prepareToPlay (double rate, int) override
    {
        pole = std::exp (-juce::MathConstants<double>::twoPi * 10.0 / rate);
        reset();
    }

    void releaseResources() override {}

    void reset() override
    {
        lastIn.fill (0.0);
        lastOut.fill (0.0);
    }

    void processBlock (juce::AudioBuffer<float>& buffer, juce::MidiBuffer&) override
    {
        for (int ch = 0; ch < std::min (buffer.getNumChannels(), 2); ++ch)
        {
            auto* d = buffer.getWritePointer (ch);
            for (int i = 0; i < buffer.getNumSamples(); ++i)
            {
                const auto x = (double) d[i];
                const auto square = a * x * x;
                lastOut[(size_t) ch] = pole * lastOut[(size_t) ch] + square - lastIn[(size_t) ch];
                lastIn[(size_t) ch] = square;
                d[i] = (float) (x + lastOut[(size_t) ch]);
            }
        }
    }

    void getStateInformation (juce::MemoryBlock&) override {}
    void setStateInformation (const void*, int) override {}

private:
    double pole = 0.0;
    std::array<double, 2> lastIn {}, lastOut {};
};
} // namespace

juce::AudioProcessor* JUCE_CALLTYPE createPluginFilter()
{
    return new Quadratic();
}
