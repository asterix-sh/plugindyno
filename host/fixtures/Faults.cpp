// One small effect built nine ways (DYNO_FIXTURE_KIND), clean and with each fault the behaviour checks look for, so
// each check is tested on a plugin whose right answer is known:
//   0 clean     every check passes
//   1 glide     its smoothing starts at the defaults, not at the settings it was prepared with (first_sample)
//   2 stale     its reset keeps the delay line and the filter (reset)
//   4 press     the swell starts whenever it is on at the start, as if pressed (press)
//   5 click     its level jumps without smoothing (jumps)
//   6 rates     its filter's coefficient is worked out for 48 kHz, whatever the rate (rates)
//   7 bypass    the host's bypass passes the input on time, not as late as the latency (bypass)
//   8 blocks    its mix is smoothed once a block, not once a sample (blocks)
//   9 flat      it clips at half of full scale (corners)
//
// The effect: the input 32 samples late (its latency), a mix of it and a one-pole low pass at 3 kHz, a level from
// -12 to 0 dB, and a swell, a switch that on its press dips the sound to nothing and back over 200 ms.

#include <juce_audio_processors/juce_audio_processors.h>

namespace
{
constexpr int kind = DYNO_FIXTURE_KIND;
constexpr int delaySamples = 32;
constexpr double swellSeconds = 0.2;

class Faults final : public juce::AudioProcessor
{
public:
    Faults()
        : AudioProcessor (BusesProperties().withInput ("Input", juce::AudioChannelSet::stereo())
                                           .withOutput ("Output", juce::AudioChannelSet::stereo()))
    {
        addParameter (mix = new juce::AudioParameterFloat (juce::ParameterID { "mix", 1 }, "Mix", 0.0f, 100.0f, 100.0f));
        addParameter (level = new juce::AudioParameterFloat (juce::ParameterID { "level", 1 }, "Level", -12.0f, 0.0f, 0.0f));
        addParameter (swell = new juce::AudioParameterBool (juce::ParameterID { "swell", 1 }, "Swell", false));
        mixNow.setCurrentAndTargetValue (1.0f);
        levelNow.setCurrentAndTargetValue (1.0f);
    }

    const juce::String getName() const override { return "DynoFaults"; }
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

    bool isBusesLayoutSupported (const BusesLayout& layout) const override
    {
        const auto main = layout.getMainOutputChannelSet();
        return main == layout.getMainInputChannelSet() && (main == juce::AudioChannelSet::mono() || main == juce::AudioChannelSet::stereo());
    }

    void prepareToPlay (double sampleRate, int) override
    {
        rate = sampleRate;
        setLatencySamples (delaySamples);
        const auto cutoffRate = kind == 6 ? 48000.0 : rate;
        lowPass = std::exp (-juce::MathConstants<double>::twoPi * 3000.0 / cutoffRate);
        mixNow.reset (rate, 0.02);
        levelNow.reset (rate, 0.02);
        lines.assign ((size_t) getTotalNumInputChannels(), {});
        clear();

        if constexpr (kind == 1)
            snapToSettings (1.0f, 1.0f);
        else
            snapToSettings (mix->get() / 100.0f, juce::Decibels::decibelsToGain (level->get()));

        wasOn = kind == 4 ? false : swell->get();
    }

    void releaseResources() override {}

    void reset() override
    {
        if constexpr (kind != 2)
            clear();

        snapToSettings (mix->get() / 100.0f, juce::Decibels::decibelsToGain (level->get()));

        wasOn = swell->get();
    }

    void processBlock (juce::AudioBuffer<float>& buffer, juce::MidiBuffer&) override
    {
        const auto gain = juce::Decibels::decibelsToGain (level->get());
        mixNow.setTargetValue (mix->get() / 100.0f);

        if constexpr (kind == 5)
            levelNow.setCurrentAndTargetValue (gain);
        else
            levelNow.setTargetValue (gain);

        const auto on = swell->get();
        // A press while it swells lets the swell finish, so it never jumps.
        if (on && ! wasOn && swellLeft == 0)
            swellLeft = (int) (swellSeconds * rate);
        wasOn = on;

        const auto blockMix = mixNow.getCurrentValue();
        if constexpr (kind == 8)
            mixNow.skip (buffer.getNumSamples());

        for (int i = 0; i < buffer.getNumSamples(); ++i)
        {
            const auto m = kind == 8 ? blockMix : mixNow.getNextValue();
            const auto g = levelNow.getNextValue();
            auto swellGain = 1.0f;

            if (swellLeft > 0)
            {
                const auto total = swellSeconds * rate;
                swellGain = (float) (0.5 + 0.5 * std::cos (juce::MathConstants<double>::twoPi * (total - swellLeft) / total));
                --swellLeft;
            }

            for (int ch = 0; ch < buffer.getNumChannels() && ch < (int) lines.size(); ++ch)
            {
                auto& line = lines[(size_t) ch];
                const auto dry = line.push (buffer.getSample (ch, i));
                line.filtered = lowPass * line.filtered + (1.0 - lowPass) * dry;
                auto out = g * swellGain * (m * (float) line.filtered + (1.0f - m) * dry);

                if constexpr (kind == 9)
                    out = juce::jlimit (-0.5f, 0.5f, out);

                buffer.setSample (ch, i, out);
            }
        }
    }

    void processBlockBypassed (juce::AudioBuffer<float>& buffer, juce::MidiBuffer& midi) override
    {
        if constexpr (kind == 7)
        {
            AudioProcessor::processBlockBypassed (buffer, midi);
            return;
        }

        for (int ch = 0; ch < buffer.getNumChannels() && ch < (int) lines.size(); ++ch)
            for (int i = 0; i < buffer.getNumSamples(); ++i)
                buffer.setSample (ch, i, lines[(size_t) ch].push (buffer.getSample (ch, i)));
    }

    void getStateInformation (juce::MemoryBlock& data) override
    {
        juce::MemoryOutputStream out (data, false);
        out.writeFloat (mix->get());
        out.writeFloat (level->get());
        out.writeBool (swell->get());
    }

    void setStateInformation (const void* data, int size) override
    {
        juce::MemoryInputStream in (data, (size_t) size, false);
        *mix = in.readFloat();
        *level = in.readFloat();
        *swell = in.readBool();

        if constexpr (kind != 4)
            wasOn = swell->get();
    }

private:
    struct Line
    {
        std::array<float, delaySamples> samples {};
        size_t at = 0;
        double filtered = 0.0;

        float push (float x)
        {
            const auto out = samples[at];
            samples[at] = x;
            at = (at + 1) % samples.size();
            return out;
        }
    };

    void clear()
    {
        for (auto& line : lines)
            line = {};

        swellLeft = 0;
    }

    void snapToSettings (float mixValue, float levelValue)
    {
        mixNow.setCurrentAndTargetValue (mixValue);
        levelNow.setCurrentAndTargetValue (levelValue);
    }

    juce::AudioParameterFloat* mix = nullptr;
    juce::AudioParameterFloat* level = nullptr;
    juce::AudioParameterBool* swell = nullptr;
    juce::SmoothedValue<float> mixNow, levelNow;
    std::vector<Line> lines;
    double rate = 48000.0, lowPass = 0.0;
    int swellLeft = 0;
    bool wasOn = false;
};
}

juce::AudioProcessor* JUCE_CALLTYPE createPluginFilter()
{
    return new Faults();
}
