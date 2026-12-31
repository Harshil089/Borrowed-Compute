# Crab bot weights (never merge)

`crab_int8.onnx` answers all four questions: bge-small-en-v1.5 (MIT), fine-tuned, dynamic int8.
It is stored gzipped in parts (the git proxy refuses large pushes):
`cat crab_int8.onnx.gz.part* | gunzip > crab_int8.onnx && sha256sum -c SHA256SUMS`
`tokenizer.json`, `labels.json` (34 labels in output order, the exact question strings),
`parity.json` (Python's results, one thread), `SHA256SUMS`. `linker.py`, `model.py` and
`run.py` are the reference for the port.

## Every call

- One (text_a, text_b) pair per call, never a batch: batching changes int8 outputs.
- BERT pair encoding with special tokens, truncated to 96 tokens, inputs `input_ids`,
  `attention_mask`, `token_type_ids` (int64, shape 1 x n). Output `logits`, 1 x 34.
- Keep only the labels of the head asked (`use:`, `priority:`, `download:`, `intent:`,
  `pc:`), then softmax over those. Confidence is the top probability.

## use, priority, download

`(question, reply)`, the reply as typed.

## computers

1. `spans = link(reply, computers)`. A computer is {name, maker, kind: laptop|desktop,
   os: mac|windows, gpu: bool (a separate card), this: bool}. maker "custom build" is never
   matched by maker. Span offsets are characters of `norm(reply)` (lowercased, curly
   apostrophe straightened, "'s" to "s"), not bytes and not the original.
2. Intent pass: ("Which computers may I use?", mark(reply, spans)). Each span becomes
   "computer", or "computers" if plural.
3. One pass per computer i: (`target ` + kind + ` ` + os + (` gpu`) + (` this computer`),
   mark(reply, spans, i)). Each span becomes "target" if it includes i, else "other", plus
   "s" if plural. Head `pc`: allowed, excluded, not_mentioned.
4. If `ambiguous(spans)`: intent = clarify. Then, for choice or all: a choice where every
   computer is not_mentioned is clarify; if any is allowed (and intent is not all) use
   exactly those; otherwise all not excluded; an empty set is clarify.
5. Confidence = the lowest of the intent's and every computer's (intent's alone for the
   other intents).

## Thresholds

Act only after the person confirms. Ask again instead when confidence is below
**0.9** for computers (picked on held-out generated data) and **0.7** for the other three
(a judgment from the first test set, not a held-out choice).

## Licence

Base model BAAI/bge-small-en-v1.5, MIT.
