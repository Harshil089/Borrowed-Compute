# Predictions of a trained model. Used by eval.py and the parity file.
import json
from model import *
def load(path):
    from transformers import AutoTokenizer, AutoModelForSequenceClassification
    return AutoTokenizer.from_pretrained(path), AutoModelForSequenceClassification.from_pretrained(path).float().eval()
def torch_logits(tok, m, pairs, n=192):
    import torch
    with torch.no_grad():
        return m(**tok([p[0] for p in pairs], [p[1] for p in pairs], return_tensors="pt", padding=True, truncation=True, max_length=n)).logits.numpy()
def probs(l):
    import numpy as np
    p = np.exp(l - l.max()); return p / p.sum()
def computers(logits, x, form="C", rule=True):
    C = x["computers"]; s = link(x["reply"], C)
    l = logits([intent_pair(form, x["reply"], C, s)] + [pc_pair(form, x["reply"], C, s, i) for i in range(len(C))])
    pi = probs(l[0][VALID["intent"]]); intent = INTENTS[int(pi.argmax())]
    ps = [probs(r[VALID["pc"]]) for r in l[1:]]; labs = [POL[int(p.argmax())] for p in ps]
    amb = rule and ambiguous(s)
    conf = float(pi.max())
    if intent in ("choice", "all"): conf = min([conf] + [float(p.max()) for p in ps])
    return outcome(intent, labs, C, amb), {c["name"]: l_ for c, l_ in zip(C, labs)}, conf

def onnx(path, tokdir, threads=2):
    """Logits from the int8 file, one pair a call: a batch changes int8 results."""
    import numpy as np, onnxruntime as ort
    from tokenizers import Tokenizer
    tok = Tokenizer.from_file(tokdir + "/tokenizer.json"); tok.enable_truncation(96); tok.no_padding()
    o = ort.SessionOptions(); o.intra_op_num_threads = threads
    s = ort.InferenceSession(path, o, providers=["CPUExecutionProvider"])
    def one(a, b):
        e = tok.encode(a, b)
        f = {"input_ids": e.ids, "attention_mask": e.attention_mask, "token_type_ids": e.type_ids}
        return s.run(None, {k: np.array([v], dtype=np.int64) for k, v in f.items()})[0][0]
    return lambda pairs: np.stack([one(*p) for p in pairs])
