# Test plugins whose answers are known. Built as VST3 only and never installed: the tests load them by path.

function(dyno_add_fixture target kind code)
    juce_add_plugin(${target}
        COMPANY_NAME "Plugin Dyno"
        PLUGIN_MANUFACTURER_CODE Dyno
        PLUGIN_CODE ${code}
        BUNDLE_ID sh.asterix.dyno.${target}
        FORMATS VST3
        PRODUCT_NAME "${target}"
        IS_SYNTH FALSE
        NEEDS_MIDI_INPUT FALSE
        NEEDS_MIDI_OUTPUT FALSE
        COPY_PLUGIN_AFTER_BUILD FALSE)

    target_sources(${target} PRIVATE Fixture.cpp)

    target_compile_definitions(${target} PUBLIC
        DYNO_FIXTURE_KIND=${kind}
        JUCE_VST3_CAN_REPLACE_VST2=0
        JUCE_USE_CURL=0
        JUCE_WEB_BROWSER=0)

    target_link_libraries(${target} PRIVATE
        juce::juce_audio_utils
        juce::juce_recommended_config_flags
        juce::juce_recommended_warning_flags)
endfunction()


dyno_add_fixture(DynoGain  0 Gain)
dyno_add_fixture(DynoDelay 1 Dlay)
dyno_add_fixture(DynoLiar  2 Liar)
dyno_add_fixture(DynoCrash 3 Crsh)
dyno_add_fixture(DynoHang  4 Hang)
dyno_add_fixture(DynoComp  5 Comp)
dyno_add_fixture(DynoCompFaulty 6 Fcmp)

# A fixture with its own source file, for those that share nothing with the effect above.
function(dyno_add_fixture_file target code source)
    juce_add_plugin(${target}
        COMPANY_NAME "Plugin Dyno"
        PLUGIN_MANUFACTURER_CODE Dyno
        PLUGIN_CODE ${code}
        BUNDLE_ID sh.asterix.dyno.${target}
        FORMATS VST3
        PRODUCT_NAME "${target}"
        IS_SYNTH FALSE
        NEEDS_MIDI_INPUT FALSE
        NEEDS_MIDI_OUTPUT FALSE
        COPY_PLUGIN_AFTER_BUILD FALSE)

    target_sources(${target} PRIVATE ${source})

    target_compile_definitions(${target} PUBLIC
        JUCE_VST3_CAN_REPLACE_VST2=0
        JUCE_USE_CURL=0
        JUCE_WEB_BROWSER=0)

    target_link_libraries(${target} PRIVATE
        juce::juce_audio_utils
        juce::juce_recommended_config_flags
        juce::juce_recommended_warning_flags)
endfunction()

dyno_add_fixture_file(DynoSaturator Satu Saturator.cpp)
dyno_add_fixture_file(DynoQuadratic Quad Quadratic.cpp)
dyno_add_fixture_file(DynoFilter Filt Filter.cpp)
dyno_add_fixture_file(DynoReverb Rvrb Reverb.cpp)
dyno_add_fixture_file(DynoWander Wndr Wander.cpp)
