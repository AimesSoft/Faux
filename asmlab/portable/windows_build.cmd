@echo off
setlocal
set TEMP=%CD%\temp
set TMP=%TEMP%
set CARGO_HOME=%CD%\cargo-home
set CARGO_TARGET_DIR=%CD%\target
set CARGO_BUILD_JOBS=1
call "C:\Program Files\Microsoft Visual Studio\2022\Community\VC\Auxiliary\Build\vcvars64.bat" || exit /b 1
set PATH=C:\Program Files\LLVM\bin;%PATH%
for %%m in (proved threaded early combined operand) do (clang -O3 -Werror -ffreestanding -c portable\%%m.c -o objects\x86_64-pc-windows-msvc\%%m.obj || exit /b 1)
llvm-lib /out:objects\x86_64-pc-windows-msvc\labcore.lib objects\x86_64-pc-windows-msvc\*.obj || exit /b 1
cargo build --locked --offline --release --manifest-path vm\Cargo.toml || exit /b 1
pushd lj\src
call msvcbuild.bat || exit /b 1
popd
