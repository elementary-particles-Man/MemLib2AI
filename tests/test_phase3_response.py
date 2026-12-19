import json, pathlib, subprocess, tempfile
with tempfile.TemporaryDirectory() as td:
 p=pathlib.Path(td); source=p/'source.md'; source.write_bytes('既存の確定成果 15か国 中国との正式会談 選曲の意図は未確認\n'.encode()); response=p/'response.txt'; response.write_text('''{"inherited_claims":{"retained":true,"claims":["15か国の会談","中国との正式会談"]},"factual_boundary":"選曲の意図は未確認","response":{},"regression_checks":["qだけで合格にしない","長文ハッシュと実受信","SIGINT"],"unresolved":[]}''',encoding='utf-8')
 out=subprocess.check_output(['python3','MemLib2AI/scripts/verify-phase3-response.py','--response',str(response),'--source',str(source)],text=True); assert json.loads(out)['status']=='PASS'
print('PASS phase3 response regression scorer')
