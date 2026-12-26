// Зчитування «Покупюрного калькулятора» NovaPay з фото. Без ІІ і без бібліотек:
// перспектива → сітка комірок за фіксованими координатами → цифри порівнянням зі зразками.
"use strict";
(function(root){
  // ---- гомографія: 4 точки → 4 точки (розвʼязуємо 8×8 методом Гауса) ----
  function homography(src, dst){            // src,dst: [[x,y]×4]; повертає f(x,y) src→dst
    var A=[], b=[];
    for(var i=0;i<4;i++){
      var x=src[i][0], y=src[i][1], u=dst[i][0], v=dst[i][1];
      A.push([x,y,1,0,0,0,-u*x,-u*y]); b.push(u);
      A.push([0,0,0,x,y,1,-v*x,-v*y]); b.push(v);
    }
    for(var c=0;c<8;c++){
      var p=c; for(var r=c+1;r<8;r++) if(Math.abs(A[r][c])>Math.abs(A[p][c])) p=r;
      var t=A[c]; A[c]=A[p]; A[p]=t; t=b[c]; b[c]=b[p]; b[p]=t;
      for(r=0;r<8;r++){ if(r===c) continue;
        var f=A[r][c]/A[c][c]; for(var k=c;k<8;k++) A[r][k]-=f*A[c][k]; b[r]-=f*b[c]; }
    }
    var h=b.map(function(v,i){ return v/A[i][i]; });
    return function(x,y){ var w=h[6]*x+h[7]*y+1; return [(h[0]*x+h[1]*y+h[2])/w,(h[3]*x+h[4]*y+h[5])/w]; };
  }

  // сіре + розмиття (box blur): гасить муар від знімання монітора
  function gray(img, radius){
    var w=img.width, h=img.height, d=img.data, g=new Float32Array(w*h), t=new Float32Array(w*h);
    for(var i=0;i<w*h;i++) g[i]=0.299*d[i*4]+0.587*d[i*4+1]+0.114*d[i*4+2];
    var r=radius|0; if(!r) return { w:w, h:h, px:g };
    for(var y=0;y<h;y++){ var s=0,n=0;               // по рядках
      for(var x=-r;x<w;x++){
        if(x+r<w){ s+=g[y*w+x+r]; n++; }
        if(x-r-1>=0){ s-=g[y*w+x-r-1]; n--; }
        if(x>=0) t[y*w+x]=s/n;
      } }
    for(x=0;x<w;x++){ s=0; n=0;                       // по стовпцях
      for(y=-r;y<h;y++){
        if(y+r<h){ s+=t[(y+r)*w+x]; n++; }
        if(y-r-1>=0){ s-=t[(y-r-1)*w+x]; n--; }
        if(y>=0) g[y*w+x]=s/n;
      } }
    return { w:w, h:h, px:g };
  }

  // вирізати чотирикутник quad (TL,TR,BR,BL у пікселях фото) у прямокутник W×H
  function warp(g, quad, W, H){
    var f=homography([[0,0],[W,0],[W,H],[0,H]], quad), out=new Float32Array(W*H);
    for(var y=0;y<H;y++) for(var x=0;x<W;x++){
      var p=f(x+0.5,y+0.5), sx=p[0]-0.5, sy=p[1]-0.5;
      var x0=Math.floor(sx), y0=Math.floor(sy), fx=sx-x0, fy=sy-y0;
      if(x0<0||y0<0||x0+1>=g.w||y0+1>=g.h){ out[y*W+x]=255; continue; }
      var i=y0*g.w+x0;
      out[y*W+x]=(g.px[i]*(1-fx)+g.px[i+1]*fx)*(1-fy)+(g.px[i+g.w]*(1-fx)+g.px[i+g.w+1]*fx)*fy;
    }
    return { w:W, h:H, px:out };
  }

  // ---- розкладка: кути — TL комірки «20 ₴», TR суми «500 ₴», BR суми «10 ₴», BL комірки «1 ₴» ----
  var W=600, H=450, SCALE=1.5;                    // сітка в одиницях 600×450, читаємо в 1.5×
  var COLS={ L:0, R:348 }, BOX_W=118, BOX_H=45;
  var ROWS=[0,60,120,180, 285,345,405];
  // номінал → [колонка, рядок]
  var CELLS={ "20":["L",0], "50":["L",1], "100":["L",2], "200":["L",3],
              "500":["R",0], "1000":["R",1], "2000":["R",2],
              "0.1":["L",4], "0.5":["L",5], "1":["L",6], "2":["R",4], "5":["R",5], "10":["R",6] };

  // область цифр комірки (без рамки), у пікселях збільшеної сітки
  function cellRect(den){
    var c=CELLS[den], k=SCALE;
    return { x:Math.round((COLS[c[0]]+10)*k), y:Math.round((ROWS[c[1]]+7)*k),
             w:Math.round((BOX_W-20)*k), h:Math.round((BOX_H-14)*k) };
  }

  // гліфи в комірці: поріг між тлом і чорнилом + проєкція на стовпці.
  // Цифра в сітці ×1.5 — ~22 px заввишки й ~14 px завширшки; злиті цифри ріжемо по найменшому чорнилу.
  var GW=10, GH=14, DIGIT_H=22, DIGIT_W=14.5;
  function glyphs(img, r){
    var v=[], x, y;
    for(y=r.y;y<r.y+r.h;y++) for(x=r.x;x<r.x+r.w;x++) v.push(img.px[y*img.w+x]);
    var sorted=v.slice().sort(function(a,b){return a-b;});
    var bg=sorted[Math.floor(v.length*0.6)], dark=sorted[Math.floor(v.length*0.01)];
    var contrast=bg-dark, thr=bg-contrast*0.45;
    var ink=function(x,y){ return img.px[y*img.w+x]<thr; };
    // рядки цифр: найгустіша смуга заввишки DIGIT_H (відсікає муар і рамки)
    var rowInk=[]; for(y=0;y<r.h;y++){ var n=0; for(x=0;x<r.w;x++) if(ink(r.x+x,r.y+y)) n++; rowInk.push(n); }
    var best=0, by=0, bh=Math.min(r.h,DIGIT_H+2);
    for(y=0;y+bh<=r.h;y++){ var s=0; for(var k=0;k<bh;k++) s+=rowInk[y+k]; if(s>best){ best=s; by=y; } }
    var ty=r.y+by, th=bh;
    var col=[]; for(x=0;x<r.w;x++){ var c=0; for(y=ty;y<ty+th;y++) if(ink(r.x+x,y)) c++; col.push(c); }
    var minCol=Math.max(2,th*0.12);                 // тонкі вертикалі муару — не чорнило
    var segs=[], start=-1;
    for(x=0;x<=r.w;x++){
      var on=x<r.w && col[x]>=minCol;
      if(on && start<0) start=x;
      if(!on && start>=0){ segs.push([start,x]); start=-1; }
    }
    var parts=[];
    segs.forEach(function(sg){
      var w=sg[1]-sg[0], n=Math.max(1,Math.round(w/DIGIT_W));
      if(w<3) return;
      var a=sg[0];
      for(var i=1;i<n;i++){                          // розріз біля очікуваної межі, де чорнила менше
        var want=sg[0]+w*i/n, cut=Math.round(want), lo=Math.round(want-w/n*0.3), hi=Math.round(want+w/n*0.3);
        for(var xx=lo;xx<=hi;xx++) if(col[xx]<col[cut]) cut=xx;
        parts.push([a,cut]); a=cut;
      }
      parts.push([a,sg[1]]);
    });
    var gl=[];
    parts.forEach(function(pt){
      var x0=r.x+pt[0], x1=r.x+pt[1], y0=ty+th, y1=ty;
      for(var yy=ty;yy<ty+th;yy++) for(var xx=x0;xx<x1;xx++) if(ink(xx,yy)){ if(yy<y0)y0=yy; if(yy+1>y1)y1=yy+1; }
      var gw=x1-x0, gh=y1-y0;
      if(gh<DIGIT_H*0.6 || gw<5) return;            // шум, тонкі смуги муару
      if(pt[0]===0 || pt[1]===r.w) return;           // торкається краю — рамка поля, цифри стоять по центру
      gl.push({ x0:x0,x1:x1,y0:y0,y1:y1, vec:norm(img,x0,y0,gw,gh,thr,bg) });
    });
    return { contrast:contrast, glyphs:gl };
  }
  // гліф → вектор GW×GH (масштаб по висоті, по центру), значення 0..1 «скільки чорнила»
  function norm(img,x0,y0,gw,gh,thr,bg){
    var vec=new Float32Array(GW*GH), s=GH/gh, ox=(GW-gw*s)/2;
    for(var j=0;j<GH;j++) for(var i=0;i<GW;i++){
      var sx=x0+(i-ox+0.5)/s-0.5, sy=y0+(j+0.5)/s-0.5;
      if(sx<x0-0.5||sx>x0+gw-0.5) continue;
      var xi=Math.max(0,Math.min(img.w-2,Math.floor(sx))), yi=Math.max(0,Math.min(img.h-2,Math.floor(sy)));
      var fx=sx-xi, fy=sy-yi, p=img.px, w=img.w;
      var val=(p[yi*w+xi]*(1-fx)+p[yi*w+xi+1]*fx)*(1-fy)+(p[(yi+1)*w+xi]*(1-fx)+p[(yi+1)*w+xi+1]*fx)*fy;
      vec[j*GW+i]=Math.max(0,Math.min(1,(bg-val)/(bg-thr)/2));
    }
    return vec;
  }

  // ---- зразки цифр (усереднені з фото екрана NovaPay; рядок GW×GH, 0..9 = частка чорнила) ----
  var BASE={"0":"00246654211368988741369998887359985469967996324999998421379999731016999973101699897311279989852138987898546996578999998424799998531246887521",
    "1":"00136653000036998500005999960000799996000069998600004699860000247986000013798610001368851000136885100013688500001368860000125885000012466400",
    "2":"13467653212589999741378888997335544579831222136884111113798411112589840112479863002479863112479863102589974210499999764249999999732678888753",
    "3":"13566653103789999741378889996224434699821123469972013689995101379998410025899962001235998311111389933542249983378778996237988997412467775310",
    "4":"11123677521113699973112489997412368999731358889974358887897457987689846999889996699999999757888999983455579986222224798511112368741111124553",
    "5":"13666665313799999853499998875359975333325996422222699976554279999887645788877885344543479723333137973344435897356888998534689998631246776532",
    "6":"11357886312368999852369998875258974233216995222210899766653199999999749999779996899632599869852148984897335897268987898514699998631235666431",
    "7":"26788887523799999983256779999211112589821111369972221248995110025997410003799521001499730011369951001148984100136997311113698521000145420000",
    "8":"02356765323589999963579988998568986579976897657997478999998536899999744789999984689877888678864458976886446897689988999657889999742356776532",
    "9":"12456653212578988752589988898489975578968995325897899743699869998789983689988998135777889811233368972244346886246888987424789887421246765321"};
  var LEARN_KEY="np_ocr_samples", MAX_LEARNED=20;  // підтверджені касиром гліфи — на цьому телефоні
  function decode(s){ var v=new Float32Array(s.length); for(var i=0;i<s.length;i++) v[i]=(s.charCodeAt(i)-48)/9; return v; }
  function encode(v){ var s=""; for(var i=0;i<v.length;i++) s+=Math.min(9,Math.round(v[i]*9)); return s; }
  function learned(){ try{ return JSON.parse(localStorage.getItem(LEARN_KEY)||"{}")||{}; }catch(e){ return {}; } }
  function templates(){                          // цифра → [вектори]
    var t={}, l=learned(), d;
    for(d in BASE) t[d]=[decode(BASE[d])];
    for(d in l) (l[d]||[]).forEach(function(s){ if(t[d]) t[d].push(decode(s)); });
    return t;
  }
  function dist(a,b){ var s=0; for(var i=0;i<a.length;i++){ var e=a[i]-b[i]; s+=e*e; } return s; }
  // найближча цифра + впевненість (наскільки друга найкраща гірша за першу)
  function classify(t, vec){
    var best=null, bd=1e9, second=1e9;
    for(var d in t){ var m=1e9; t[d].forEach(function(v){ m=Math.min(m,dist(v,vec)); });
      if(m<bd){ second=bd; bd=m; best=d; } else if(m<second) second=m; }
    return { digit:best, margin:(second-bd)/(second+1e-6) };
  }

  // Головне: фото (ImageData) + 4 кути → { "20": {value, sure, glyphs}, … } і вирівняна сітка для показу.
  var FAINT=49, SURE_MARGIN=0.25;
  function read(imageData, quad){
    var img=warp(gray(imageData,1), quad, W*SCALE, H*SCALE), t=templates(), out={};
    for(var den in CELLS){
      var r=glyphs(img, cellRect(den)), sure=true, digits="";
      if(r.contrast<FAINT || !r.glyphs.length){            // бліда комірка — у NovaPay так виглядає 0
        out[den]={ value:0, sure:r.contrast<FAINT-2, glyphs:[] }; continue;
      }
      r.glyphs.forEach(function(g){ var c=classify(t,g.vec); digits+=c.digit; if(c.margin<SURE_MARGIN) sure=false; });
      if(r.glyphs.length>4 || r.contrast<FAINT+6) sure=false;
      out[den]={ value:parseInt(digits,10)||0, sure:sure, glyphs:r.glyphs.map(function(g){ return encode(g.vec); }) };
    }
    return { cells:out, grid:img };
  }
  // касир підтвердив значення: запамʼятати гліфи тих комірок, де їх стільки ж, скільки цифр
  function learn(res, finalValues){
    var l=learned();
    for(var den in res.cells){
      var g=res.cells[den].glyphs, v=String(finalValues[den]==null?"":finalValues[den]);
      if(!g.length || g.length!==v.length) continue;
      for(var i=0;i<g.length;i++){ var a=l[v[i]]=l[v[i]]||[]; a.push(g[i]); if(a.length>MAX_LEARNED) a.shift(); }
    }
    try{ localStorage.setItem(LEARN_KEY, JSON.stringify(l)); }catch(e){}
  }

  root.NPOCR={ read:read, learn:learn, gray:gray, warp:warp, CELLS:CELLS, W:W, H:H, SCALE:SCALE,
               cellRect:cellRect, glyphs:glyphs };
})(typeof window!=="undefined"?window:this);
