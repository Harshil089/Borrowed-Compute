# Crab (Hermit) model v2 weights (never merge)

bge-small-en-v1.5 (MIT), fine-tuned, dynamic int8, one file for everything. Stored gzipped in parts:
`cat crab_int8.onnx.gz.part* | gunzip > crab_int8.onnx && sha256sum -c SHA256SUMS`

One (text_a, text_b) pair per call, never a batch. Heads in `labels.json` (`head:label`):
topic, use, priority, confirm, size from one pass of (what was just asked, reply); intent and pc for
the computers question, as in v1 (`crab-weights` branch).

## Training again (4 CPU cores, about 75 minutes)

In a venv with torch (CPU), transformers<5, onnx, onnxruntime 1.24 (what `ort` 2.0.0-rc.12 links; other versions score the int8 file differently), tokenizers, numpy. The scripts expect
`~/crab/{src,data,test,ref}`: `train/*.py` in `src/`, `train/data/*.jsonl` (gunzipped) in `data/`
(`blind.jsonl` in `test/`), and `ref/` holding the research folder of the `agent-crab-bot-research`
branch plus `linker.py` and `model.py`.

    python gen.py                                  # 30,000 template messages
    python train.py 3 6e-5 ~/crab/m1               # c.jsonl is left for the second pass
    python train.py 2 3e-5 ~/crab/m2 ~/crab/m1
    python export.py ~/crab/m2 OUT                 # OUT/model.onnx is crab_int8.onnx
    cp ~/crab/m2/{tokenizer,labels}.json OUT/
    python eval.py v2 OUT ~/crab/test/blind.jsonl  # and: python pcs.py OUT
    python parity.py OUT OLD_PARITY.json parity.json ~/crab/test/blind.jsonl

Releasing: `crates/bc-crab/src/pack.rs` fixes the three files' SHA-256, `.github/crab-model.sh`
names this branch, and `release.yml` must publish the release `crab-model-v2`.

All messages (a, b, c, blind) were written by Claude agents and have had no human check.
