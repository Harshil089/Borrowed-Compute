#!/bin/sh
# Puts the crab model's three files in the folder given, from the `crab-weights-v2` branch,
# which holds them because a model is too big for this branch's history.
set -eu
out=$1
mkdir -p "$out"
git fetch -q --depth 1 origin crab-weights-v2
for f in SHA256SUMS tokenizer.json labels.json; do git show "FETCH_HEAD:$f" > "$out/$f"; done
for part in 00 01 02 03 04 05; do git show "FETCH_HEAD:crab_int8.onnx.gz.part$part"; done | gunzip > "$out/crab_int8.onnx"
cd "$out"
want=$(grep -E ' \*?(crab_int8\.onnx|tokenizer\.json|labels\.json)$' SHA256SUMS)
if command -v sha256sum >/dev/null; then echo "$want" | sha256sum -c -; else echo "$want" | shasum -a 256 -c -; fi
mv crab_int8.onnx model.onnx
