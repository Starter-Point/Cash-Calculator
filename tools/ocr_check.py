# Перевірка OCR на фото з assets/ocr-samples (не в git): точні кути й кути, зсунуті на ±6/±10 px.
# Запуск: docker run --rm -v "$PWD":/app:ro mcr.microsoft.com/playwright/python:v1.49.0-noble \
#   sh -c "pip install -q playwright==1.49.0; python3 /app/tools/ocr_check.py"
import json, subprocess, time, random
from playwright.sync_api import sync_playwright
srv=subprocess.Popen(["python3","-m","http.server","8099","-d","/app"],stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL); time.sleep(1)
Q={"p1":[[163,522],[750,520],[740,962],[180,970]],"p2":[[178,462],[808,467],[787,962],[180,943]]}
T={"p1":{"20":16,"50":14,"100":19,"200":3,"500":13,"1000":37,"2000":0,"0.1":0,"0.5":14,"1":52,"2":9,"5":19,"10":4},
   "p2":{"20":24,"50":12,"100":29,"200":21,"500":26,"1000":8,"2000":0,"0.1":0,"0.5":0,"1":48,"2":17,"5":19,"10":2}}
JS="""async ([src,quads])=>{
 const im=new Image(); im.src=src; await im.decode();
 const c=document.createElement('canvas'); c.width=im.width; c.height=im.height;
 const x=c.getContext('2d'); x.drawImage(im,0,0); const id=x.getImageData(0,0,c.width,c.height);
 return quads.map(q=>{ const r=NPOCR.read(id,q).cells; const o={}; for(const d in r) o[d]=[r[d].value,r[d].sure]; return o; }); }"""
random.seed(1)
with sync_playwright() as pw:
    b=pw.chromium.launch(); pg=b.new_page(); pg.goto("http://localhost:8099/public/manifest.webmanifest")
    pg.add_script_tag(url="http://localhost:8099/public/ocr.js")
    for J in (0,6,10):
        tot=ok=wrong_sure=unsure=0
        for n,q in Q.items():
            qs=[[[x+random.uniform(-J,J),y+random.uniform(-J,J)] for x,y in q] for _ in range(1 if J==0 else 15)]
            for res in pg.evaluate(JS,["/assets/ocr-samples/"+n+".jpg",qs]):
                for d,(v,s) in res.items():
                    tot+=1; good=v==T[n][d]; ok+=good
                    if not good and s: wrong_sure+=1
                    if not s: unsure+=1
                    if not good and s: print("  ",n,d,"truth",T[n][d],"got",v,"sure",s)
        print(f"зсув ±{J}px: правильно {ok}/{tot} = {ok/tot:.1%}, помилок без підсвітки {wrong_sure}, підсвічено {unsure}")
        assert wrong_sure==0 and (J>6 or ok==tot), "OCR погіршився"
    b.close()
srv.kill()
