# Test plugins whose answers are known. Built as VST3 only and never installed: the tests load them by path.

# A fixture from its own source file; those made from Fixture.cpp say which of its effects with KIND.
function(dyno_add_fixture target code source)
    cmake_parse_arguments(FIXTURE "" "KIND" "" ${ARGN})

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

    set(definitions JUCE_VST3_CAN_REPLACE_VST2=0 JUCE_USE_CURL=0 JUCE_WEB_BROWSER=0)
    if(DEFINED FIXTURE_KIND)
        list(PREPEND definitions DYNO_FIXTURE_KIND=${FIXTURE_KIND})
    endif()
    target_compile_definitions(${target} PUBLIC ${definitions})

    target_link_libraries(${target} PRIVATE
        juce::juce_audio_utils
        juce::juce_recommended_config_flags
        juce::juce_recommended_warning_flags)
endfunction()

dyno_add_fixture(DynoGain       Gain Fixture.cpp KIND 0)
dyno_add_fixture(DynoDelay      Dlay Fixture.cpp KIND 1)
dyno_add_fixture(DynoLiar       Liar Fixture.cpp KIND 2)
dyno_add_fixture(DynoCrash      Crsh Fixture.cpp KIND 3)
dyno_add_fixture(DynoHang       Hang Fixture.cpp KIND 4)
dyno_add_fixture(DynoComp       Comp Fixture.cpp KIND 5)
dyno_add_fixture(DynoCompFaulty Fcmp Fixture.cpp KIND 6)
dyno_add_fixture(DynoPrograms   Prog Fixture.cpp KIND 7)

dyno_add_fixture(DynoFaults        Flt0 Faults.cpp KIND 0)
dyno_add_fixture(DynoFaultsGlide   Flt1 Faults.cpp KIND 1)
dyno_add_fixture(DynoFaultsStale   Flt2 Faults.cpp KIND 2)
dyno_add_fixture(DynoFaultsPress   Flt4 Faults.cpp KIND 4)
dyno_add_fixture(DynoFaultsClick   Flt5 Faults.cpp KIND 5)
dyno_add_fixture(DynoFaultsRates   Flt6 Faults.cpp KIND 6)
dyno_add_fixture(DynoFaultsBypass  Flt7 Faults.cpp KIND 7)
dyno_add_fixture(DynoFaultsBlocks  Flt8 Faults.cpp KIND 8)
dyno_add_fixture(DynoFaultsFlat    Flt9 Faults.cpp KIND 9)

dyno_add_fixture(DynoSaturator Satu Saturator.cpp)
dyno_add_fixture(DynoQuadratic Quad Quadratic.cpp)
dyno_add_fixture(DynoFilter    Filt Filter.cpp)
dyno_add_fixture(DynoReverb    Rvrb Reverb.cpp)
dyno_add_fixture(DynoWander    Wndr Wander.cpp)
