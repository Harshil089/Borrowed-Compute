export NEEDLE_TELEMETRY=0; P=../venv/bin/python
$P run_ft.py ft_bge BAAI/bge-small-en-v1.5 14 1e-4 > ft_bge.log 2>&1
$P run_ft.py ft_minilm sentence-transformers/all-MiniLM-L6-v2 14 1e-4 > ft_minilm.log 2>&1
$P run_ft.py ft_deberta microsoft/deberta-v3-xsmall 8 8e-5 > ft_deberta.log 2>&1
echo DONE
