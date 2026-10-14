#include <cstdint>
#include <iostream>
#include <string>
#include <vector>

#include "shaderc/shaderc.h"
#include "src/tint/api/tint.h"

int main() {
    constexpr char glsl[] =
        "#version 450\n"
        "layout(local_size_x=1, local_size_y=1, local_size_z=1) in;\n"
        "void main() {}\n";
    shaderc_compiler_t compiler = shaderc_compiler_initialize();
    if (!compiler) return 10;
    shaderc_compile_options_t options = shaderc_compile_options_initialize();
    if (!options) {
        shaderc_compiler_release(compiler);
        return 11;
    }
    shaderc_compile_options_set_target_env(options, shaderc_target_env_vulkan,
                                            shaderc_env_version_vulkan_1_1);
    shaderc_compilation_result_t compiled = shaderc_compile_into_spv(
        compiler, glsl, sizeof(glsl) - 1, shaderc_compute_shader, "smoke.comp", "main", options);
    if (!compiled || shaderc_result_get_compilation_status(compiled) !=
                         shaderc_compilation_status_success) {
        if (compiled) std::cerr << shaderc_result_get_error_message(compiled) << '\n';
        if (compiled) shaderc_result_release(compiled);
        shaderc_compile_options_release(options);
        shaderc_compiler_release(compiler);
        return 12;
    }
    const auto* words = reinterpret_cast<const uint32_t*>(shaderc_result_get_bytes(compiled));
    const size_t count = shaderc_result_get_length(compiled) / sizeof(uint32_t);
    if (count < 5 || words[0] != 0x07230203u) {
        std::cerr << "shaderc did not return SPIR-V words\n";
        shaderc_result_release(compiled);
        shaderc_compile_options_release(options);
        shaderc_compiler_release(compiler);
        return 13;
    }
    tint::Initialize();
    auto wgsl = tint::SpirvToWgsl(std::vector<uint32_t>(words, words + count));
    if (wgsl != tint::Success) {
        std::cerr << wgsl.Failure().reason << '\n';
        tint::Shutdown();
        shaderc_result_release(compiled);
        shaderc_compile_options_release(options);
        shaderc_compiler_release(compiler);
        return 14;
    }
    const std::string& output = wgsl.Get();
    if (output.find("@compute") == std::string::npos ||
        output.find("@workgroup_size(1u, 1u, 1u)") == std::string::npos) {
        std::cerr << "WGSL semantic assertion failed\n";
        tint::Shutdown();
        shaderc_result_release(compiled);
        shaderc_compile_options_release(options);
        shaderc_compiler_release(compiler);
        return 15;
    }
    std::cout << output;
    tint::Shutdown();
    shaderc_result_release(compiled);
    shaderc_compile_options_release(options);
    shaderc_compiler_release(compiler);
    return 0;
}
