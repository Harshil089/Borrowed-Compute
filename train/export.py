import sys, torch
from transformers import AutoTokenizer, AutoModelForSequenceClassification
from onnxruntime.quantization import quantize_dynamic, QuantType
d, out = sys.argv[1], sys.argv[2]
m = AutoModelForSequenceClassification.from_pretrained(d, attn_implementation="eager").float().eval(); m.config.return_dict = False
tok = AutoTokenizer.from_pretrained(d); b = tok(["a b", "c"], ["d", "e f g"], return_tensors="pt", padding=True)
names = ["input_ids", "attention_mask", "token_type_ids"]
class W(torch.nn.Module):
    def __init__(s): super().__init__(); s.m = m
    def forward(s, i, a, t): return s.m(input_ids=i, attention_mask=a, token_type_ids=t)[0]
torch.onnx.export(W().eval(), tuple(b[n] for n in names), out + "/model_fp32.onnx", input_names=names, output_names=["logits"], dynamic_axes={n: {0: "b", 1: "s"} for n in names} | {"logits": {0: "b"}}, dynamo=False, opset_version=17)
quantize_dynamic(out + "/model_fp32.onnx", out + "/model.onnx", weight_type=QuantType.QInt8)
