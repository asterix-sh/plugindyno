// One small effect built five ways (DYNO_FIXTURE_KIND), so the host and the measurements are tested on plugins
// whose right answer is known:
//   0 gain   output = input times the gain in dB; at 0 dB the output is the input, bit for bit
//   1 delay  delays by 64 samples and reports 64 samples of latency
//   2 liar   delays by 64 samples and reports none
//   3 crash  crashes on its first block
//   4 hang   never returns from its first block

#include <juce_audio_processors/juce_audio_processors.h>

namespace
{
constexpr int delaySamples = 64;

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

    void prepareToPlay (double, int) override
    {
        line.setSize (getTotalNumOutputChannels(), delaySamples);
        line.clear();
        writeIndex = 0;
        setLatencySamples (DYNO_FIXTURE_KIND == 1 ? delaySamples : 0);
    }

    void releaseResources() override {}

    void reset() override
    {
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
    int writeIndex = 0;
};
} // namespace

juce::AudioProcessor* JUCE_CALLTYPE createPluginFilter()
{
    return new Fixture();
}
