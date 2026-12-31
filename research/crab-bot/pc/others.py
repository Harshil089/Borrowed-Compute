# The three other questions, on the first test set, with the same int8 file.
import json, sys
from run import *
lg = onnx(sys.argv[1], "ft_D"); T = json.load(open("../test.json"))
def one(q, text):
    p = probs(lg([(Q[q], text)])[0][VALID[q]]); i = int(p.argmax())
    return LABELS[VALID[q][i]].split(":")[1], float(p[i])
if __name__ == "__main__":
    R = [(x, *one(x["q"], x["text"])) for x in T if x["q"] in Q]
    for q in Q:
        r = [a for a in R if a[0]["q"] == q]; print(q, sum(a[0]["gold"] == a[1] for a in r), "/", len(r))
    for t in (0, .7, .9):
        k = [a for a in R if a[2] >= t]; print(f"conf>={t}: answered {len(k)}/{len(R)} right {sum(a[0]['gold'] == a[1] for a in k)}")
