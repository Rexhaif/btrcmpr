# Pi 5 row-stride scoring probe

Input: the 8,474,240-byte Squash x-ray file, split as at level 22 with four workers. Each of eight blocks scores 8,161 distances on 48 sample positions. The CPU and GPU use the same integer score. All 65,288 scores matched after every run.

[Wall times in milliseconds](timings.csv): four warmup rounds, 16 measured rounds, rotating method order. Each CPU run starts four workers. GPU runs use V3D 7.1.10.2 with Mesa V3DV 26.2.0, one prepared pipeline, coherent shared memory and one dispatch per file. Resident time includes submission and fence wait. The copy variant also copies the input into the mapped buffer and the scores out. Pipeline creation, file I/O, candidate selection and the rest of compression are outside the timings.

To reproduce with Vulkan development headers, a C compiler, Rust and glslangValidator:

    rustc --edition=2024 -O -Ctarget-cpu=native --crate-type=staticlib cpu.rs -o libcpu.a
    cc -O3 -std=gnu17 probe.c libcpu.a -o probe -l:libvulkan.so.1 -lm -lpthread -ldl
    glslangValidator -V stride.comp -o stride.spv
    VK_DRIVER_FILES=/usr/share/vulkan/icd.d/broadcom_icd.json ./probe /path/to/x-ray stride.spv

Use grouped.comp to test workgroup-local caching of anchor positions and values.
