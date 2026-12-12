#!/bin/bash
# Translates Black & White v1.20 and the DLLs it loads from the install.
#   out/bw1/translate.sh /path/to/runblack-decrypted.exe /path/to/black-and-white
set -e

exe=$(realpath "$1")
game=$(realpath "$2")
cd "$(git rev-parse --show-toplevel)"
args=(
    --exe "$exe"
    --out out/bw1
    --scan-immediates
    --scan-memory
    # Imports Theseus does not implement; they stop the program if called.
    --deferred-imports-file out/bw1/deferred-imports.txt
    # Where unreal-bw1 stops the game to drive its camera: the call of
    # LH3DTech::UpdateCamera in GCamera::Update.
    --probe 442622
)
# In load order: each after the DLLs it imports.
# The plug-ins the game loads at runtime are linked in too, for LoadLibrary to find.
for dll in LHLogR.dll QMixer.dll LHaudiodllR.dll LHMultiplayerR.dll MSVCRTD.DLL MFC42D.DLL LHDialogLib.dll IFC22.dll wearasr.dll DSETUP.dll binkw32.dll "Plug Ins/ScriptLibraryR.dll" "Plug Ins/LanguageR.dll"; do
    args+=(--dll "$game/$dll")
done
cargo run --release -p tc -- "${args[@]}"
echo cargo build --release --manifest-path out/bw1/Cargo.toml
