// dyno-host: loads one plugin and answers commands about it over a pipe.
//
// Each request is one line of JSON on stdin; each answer is one line of JSON on stdout. A request or answer
// carrying audio says so with "audio": { "channels": C, "frames": N }, and C * N little-endian 32-bit floats,
// planar, follow its line directly. Answers echo the request's "seq" and say "ok": true, or "ok": false with an
// "error". Plugins write to stdout too, so the protocol keeps the real stdout to itself and points file
// descriptor 1 at stderr before any plugin is loaded.

#include "Host.h"

#include <cstdio>
#include <mutex>
#include <stdexcept>
#include <string>
#include <thread>

#if JUCE_WINDOWS
 #include <fcntl.h>
 #include <io.h>
 #define dup _dup
 #define dup2 _dup2
 #define fileno _fileno
#else
 #include <unistd.h>
#endif

namespace
{
bool readLine (std::FILE* in, std::string& line)
{
    line.clear();

    for (int c = std::fgetc (in); c != EOF; c = std::fgetc (in))
    {
        if (c == '\n')
            return true;

        line.push_back ((char) c);
    }

    return ! line.empty();
}

bool readAudio (std::FILE* in, const juce::var& header, dyno::Audio& audio)
{
    audio.channels = (int) header["channels"];
    audio.frames = (int) header["frames"];

    if (audio.channels < 0 || audio.frames < 0 || audio.channels > 64)
        return false;

    audio.samples.resize ((size_t) audio.channels * (size_t) audio.frames);
    return std::fread (audio.samples.data(), sizeof (float), audio.samples.size(), in) == audio.samples.size();
}

// Answers and events come from different threads, and each line, with its audio, must reach the pipe whole.
std::mutex writing;

void writeAnswer (std::FILE* out, juce::var answer, const dyno::Audio* audio)
{
    const std::scoped_lock lock (writing);

    if (audio != nullptr && audio->channels > 0)
    {
        auto header = juce::var (new juce::DynamicObject());
        header.getDynamicObject()->setProperty ("channels", audio->channels);
        header.getDynamicObject()->setProperty ("frames", audio->frames);
        answer.getDynamicObject()->setProperty ("audio", header);
    }

    const auto line = juce::JSON::toString (answer, juce::JSON::FormatOptions{}.withSpacing (juce::JSON::Spacing::none)) + "\n";
    std::fwrite (line.toRawUTF8(), 1, line.getNumBytesAsUTF8(), out);

    if (audio != nullptr && audio->channels > 0)
        std::fwrite (audio->samples.data(), sizeof (float), audio->samples.size(), out);

    std::fflush (out);
}

juce::var failure (const juce::var& seq, const juce::String& message)
{
    auto r = juce::var (new juce::DynamicObject());
    r.getDynamicObject()->setProperty ("seq", seq);
    r.getDynamicObject()->setProperty ("ok", false);
    r.getDynamicObject()->setProperty ("error", message);
    return r;
}

void serve (dyno::Host& host, std::FILE* in, std::FILE* out)
{
    std::string line;
    dyno::Audio input, output;

    while (readLine (in, line))
    {
        const auto request = juce::JSON::parse (juce::String::fromUTF8 (line.data(), (int) line.size()));
        const auto seq = request["seq"];

        if (! request.isObject())
        {
            writeAnswer (out, failure (seq, "a request must be one line of JSON, an object"), nullptr);
            continue;
        }

        input = {};
        output = {};

        if (request.hasProperty ("audio") && ! readAudio (in, request["audio"], input))
        {
            writeAnswer (out, failure (seq, "the audio after the request was cut short or malformed"), nullptr);
            return;
        }

        const auto command = request["cmd"].toString();

        if (command == "quit")
        {
            auto bye = juce::var (new juce::DynamicObject());
            bye.getDynamicObject()->setProperty ("seq", seq);
            bye.getDynamicObject()->setProperty ("ok", true);
            writeAnswer (out, bye, nullptr);
            return;
        }

        try
        {
            auto answer = host.handle (command, request, input, output);
            answer.getDynamicObject()->setProperty ("seq", seq);
            answer.getDynamicObject()->setProperty ("ok", true);
            writeAnswer (out, answer, &output);
        }
        catch (const std::exception& e)
        {
            writeAnswer (out, failure (seq, e.what()), nullptr);
        }
    }
}
} // namespace

int main()
{
    auto* out = fdopen (dup (fileno (stdout)), "wb");
    dup2 (fileno (stderr), fileno (stdout));

   #if JUCE_WINDOWS
    _setmode (_fileno (stdin), _O_BINARY);
    _setmode (_fileno (out), _O_BINARY);
   #endif

    if (out == nullptr)
        return 1;

    juce::ScopedJuceInitialiser_GUI juce;
    auto host = std::make_unique<dyno::Host> ([out] (juce::var event) { writeAnswer (out, std::move (event), nullptr); });

    std::thread reader ([&]
    {
        serve (*host, stdin, out);
        juce::MessageManager::callAsync ([] { juce::MessageManager::getInstance()->stopDispatchLoop(); });
    });

    // runDispatchLoop() hands over to [NSApp run] on a Mac, and a console program has no NSApp, so the loop is
    // pumped here until the reader stops it.
    while (juce::MessageManager::getInstance()->runDispatchLoopUntil (20))
    {
    }

    reader.join();

    host->unloadOnMessageThread();
    host.reset();
    std::fclose (out);
    return 0;
}
