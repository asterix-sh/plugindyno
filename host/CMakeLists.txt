cmake_minimum_required(VERSION 3.22)

if(NOT CMAKE_OSX_DEPLOYMENT_TARGET)
    set(CMAKE_OSX_DEPLOYMENT_TARGET "11.0" CACHE STRING "Minimum macOS version" FORCE)
endif()

set(DYNO_LANGUAGES C CXX)
if(CMAKE_HOST_APPLE)
    list(APPEND DYNO_LANGUAGES OBJC OBJCXX)
endif()

project(PluginDynoHost VERSION 0.1.0 LANGUAGES ${DYNO_LANGUAGES})

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)
set(CMAKE_EXPORT_COMPILE_COMMANDS ON)

add_subdirectory(libs/JUCE EXCLUDE_FROM_ALL)

juce_add_console_app(dyno-host PRODUCT_NAME "dyno-host")

# A plugin carries its own copy of JUCE. Were the helper's symbols visible, the dynamic linker would merge the
# plugin's weak ones (inline functions, templates) with the helper's, and two builds of JUCE would share code.
set_target_properties(dyno-host PROPERTIES CXX_VISIBILITY_PRESET hidden OBJCXX_VISIBILITY_PRESET hidden
                                           VISIBILITY_INLINES_HIDDEN ON)

target_sources(dyno-host PRIVATE src/Main.cpp src/Host.cpp)

# The VST3 SDK JUCE carries, for asking a plugin for its latency itself (Host.cpp, latencyOf).
target_include_directories(dyno-host SYSTEM PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}/libs/JUCE/modules/juce_audio_processors_headless/format_types/VST3_SDK)

target_compile_definitions(dyno-host PRIVATE
    DYNO_HOST_VERSION="${PROJECT_VERSION}"
    JUCE_PLUGINHOST_VST3=1
    JUCE_PLUGINHOST_AU=1
    JUCE_MODAL_LOOPS_PERMITTED=1
    JUCE_USE_CURL=0
    JUCE_WEB_BROWSER=0)

target_link_libraries(dyno-host PRIVATE
    juce::juce_audio_processors
    juce::juce_recommended_config_flags
    juce::juce_recommended_warning_flags)

# The generic view JUCE gives an Audio Unit without a window of its own is in CoreAudioKit.
if(APPLE)
    target_link_libraries(dyno-host PRIVATE "-framework CoreAudioKit")
endif()

add_subdirectory(fixtures)
