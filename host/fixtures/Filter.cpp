// DynoFilter: a fixed low shelf (200 Hz, +6 dB, Q 0.707) into a second-order low-pass (8 kHz, Q 0.707), both from
// Robert Bristow-Johnson's cookbook and run per sample in double precision, so a response measurement has an exact
// answer to match.

#include <juce_audio_processors/juce_audio_processors.h>

namespace
{
struct Biquad
{
    double b0 = 1.0, b1 = 0.0, b2 = 0.0, a1 = 0.0, a2 = 0.0;

    static Biquad normalised (double c0, double c1, double c2, double d0, double d1, double d2)
    {
        return { c0 / d0, c1 / d0, c2 / d0, d1 / d0, d2 / d0 };
    }

    static Biquad lowShelf (double frequency, double q, double gainDb, double rate)
    {
        const auto w = juce::MathConstants<double>::twoPi * frequency / rate;
        const auto cosW = std::cos (w), alpha = std::sin (w) / (2.0 * q);
        const auto a = std::pow (10.0, gainDb / 40.0), s = 2.0 * std::sqrt (a) * alpha;
        return normalised (a * ((a + 1.0) - (a - 1.0) * cosW + s),
                           2.0 * a * ((a - 1.0) - (a + 1.0) * cosW),
                           a * ((a + 1.0) - (a - 1.0) * cosW - s),
                           (a + 1.0) + (a - 1.0) * cosW + s,
                           -2.0 * ((a - 1.0) + (a + 1.0) * cosW),
                           (a + 1.0) + (a - 1.0) * cosW - s);
    }

    static Biquad lowPass (double frequency, double q, double rate)
    {
        const auto w = juce::MathConstants<double>::twoPi * frequency / rate;
        const auto cosW = std::cos (w), alpha = std::sin (w) / (2.0 * q);
        const auto b = (1.0 - cosW) / 2.0;
        return normalised (b, 2.0 * b, b, 1.0 + alpha, -2.0 * cosW, 1.0 - alpha);
    }
};

// One channel's state for one filter, in transposed direct form II.
struct State
{
    double s1 = 0.0, s2 = 0.0;

    double next (const Biquad& f, double x)
    {
        const auto y = f.b0 * x + s1;
        s1 = f.b1 * x - f.a1 * y + s2;
        s2 = f.b2 * x - f.a2 * y;
        return y;
    }
};

class Filter final : public juce::AudioProcessor
{
public:
    Filter()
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

    void prepareToPlay (double rate, int) override
    {
        shelf = Biquad::lowShelf (200.0, juce::MathConstants<double>::sqrt2 / 2.0, 6.0, rate);
        lowPass = Biquad::lowPass (8000.0, juce::MathConstants<double>::sqrt2 / 2.0, rate);
        reset();
    }

    void releaseResources() override {}

    void reset() override
    {
        for (auto& s : states)
            s = {};
    }

    void processBlock (juce::AudioBuffer<float>& buffer, juce::MidiBuffer&) override
    {
        for (int ch = 0; ch < std::min (buffer.getNumChannels(), 2); ++ch)
        {
            auto* d = buffer.getWritePointer (ch);
            auto& [first, second] = states[(size_t) ch];
            for (int i = 0; i < buffer.getNumSamples(); ++i)
                d[i] = (float) second.next (lowPass, first.next (shelf, (double) d[i]));
        }
    }

private:
    Biquad shelf, lowPass;
    std::array<std::pair<State, State>, 2> states;
};
} // namespace

juce::AudioProcessor* JUCE_CALLTYPE createPluginFilter()
{
    return new Filter();
}
