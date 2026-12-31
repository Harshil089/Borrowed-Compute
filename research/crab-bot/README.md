# Crab bot research: scripts and data

Research only, not product code. Run from `work/` on Linux with Python 3.13 and:
`torch (CPU) transformers sentence-transformers model2vec onnx onnxruntime tokenizers scikit-learn cactus-needle llama-cpp-python`.

The recommended model, from nothing (about 11 minutes of training on 4 cores for bge-small):

    python run_ft.py ft_bge BAAI/bge-small-en-v1.5 14 1e-4   # weights into work/ft_ft_bge
    python export.py                                          # work/bot.onnx, work/bot_int8.onnx
    python run_onnx.py onnx_int8 bot_int8.onnx 2
    python analyze.py                                         # needs every res_*.json, which are kept here
    cargo run --release --manifest-path ../rust/Cargo.toml -- "$PWD"

`train.json` (2,635 rows) and `test.json` (210) were written by two separate Claude agents
that could not see each other's file. Labels have had no human check.
`run_needle.py` needs `NEEDLE_TELEMETRY=0` (the package reports usage by default).
`run_llm.py` takes a model name, a GGUF path and the examples per label (0, 1 or 2).
Weights are not committed.

## The computers question for any names (`pc/`)

Code (`linker.py`) replaces each phrase that means a computer; the model judges the sentence.
One model now answers all four questions. From `pc/`, after unpacking the two `.json.gz`:

    python train.py C 3 8e-5 ft_C          # about 30 minutes on 4 cores
    python train.py C 2 3e-5 ft_D ft_C     # replays the other three questions, 12 minutes
    python export.py                       # crab_int8.onnx
    python eval.py crab_int8.onnx          # first test (320), dev, the old 60
    python eval2.py crab_int8.onnx         # second, fresh test (300)
    python others.py crab_int8.onnx        # use, priority, download
    python parity.py crab_int8.onnx

The linker gained a fix (typos no longer swallow "no") after the last training run.
The released weights are on the `crab-weights` branch.
