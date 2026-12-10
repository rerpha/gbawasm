#!/bin/bash
# Downloads freely-licensed GBA hardware test suites into test-assets/
# (gitignored; tests that use them skip cleanly when absent).
#  - jsmolka/gba-tests (MPL-2.0): ARM, Thumb, Memory, BIOS, Save, Unsafe
#  - PeterLemon/GBA: bare-metal BIOS & LCD/OBJ rotation-scaling reference PNGs
set -e
cd "$(dirname "$0")/.."
mkdir -p test-assets

mkdir -p test-assets/gba-tests && cd test-assets/gba-tests
for f in LICENSE arm/arm.gba thumb/thumb.gba memory/memory.gba bios/bios.gba \
         ppu/hello.gba ppu/shades.gba ppu/stripes.gba \
         save/none.gba save/sram.gba save/flash64.gba save/flash128.gba unsafe/unsafe.gba; do
  if [ ! -f "$f" ]; then
    mkdir -p "$(dirname "$f")"
    curl -sSL -o "$f" "https://raw.githubusercontent.com/jsmolka/gba-tests/master/$f"
  fi
done
cd ../..
echo "gba-tests ok"

mkdir -p test-assets/peterlemon && cd test-assets/peterlemon
for base in LCD/BG/BGMode0/BGMode0 LCD/BG/BGMode7/BGMode7 \
            LCD/BG/BGRotZoomMode3/BGRotZoomMode3 LCD/BG/BGRotZoomMode4/BGRotZoomMode4 \
            LCD/BG/BGRotZoomMode5/BGRotZoomMode5 \
            LCD/OBJ/OBJRotZoom4BPP/OBJRotZoom4BPP LCD/OBJ/OBJRotZoom8BPP/OBJRotZoom8BPP; do
  if [ ! -f "${base}.gba" ]; then
    mkdir -p "$(dirname "$base")"
    curl -sSL -o "${base}.gba" "https://raw.githubusercontent.com/PeterLemon/GBA/master/${base}.gba"
    curl -sSL -o "${base}.png" "https://raw.githubusercontent.com/PeterLemon/GBA/master/${base}.png"
  fi
done
cd ../..
echo "peterlemon ok"
