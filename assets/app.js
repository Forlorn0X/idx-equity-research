(function(){
  // Per-run CSRF token rendered into <meta name="idx-token">. Every write
  // (fetch POST, export link, form) must present it; the server also sets an
  // HttpOnly SameSite=Strict cookie when the startup ?token= URL is opened.
  var CSRF_TOKEN='';
  (function(){
    var m=document.querySelector('meta[name="idx-token"]');
    CSRF_TOKEN=(m&&m.getAttribute('content'))||'';
  })();
  function csrfToken(){ return CSRF_TOKEN; }
  function csrfHeaders(extra){
    var h=extra||{};
    var t=csrfToken();
    if(t)h['X-Idx-Token']=t;
    return h;
  }
  window.IDX_CSRF_TOKEN=csrfToken();
  function withToken(url){
    var t=csrfToken();
    if(!t)return url;
    return url+(url.indexOf('?')===-1?'?':'&')+'token='+encodeURIComponent(t);
  }
  window.IDX_withToken=withToken;
  window.IDX_fetch=function(url,opts){
    opts=opts||{};
    var method=(opts.method||'GET').toUpperCase();
    if(method!=='GET'&&method!=='HEAD'){ opts.headers=csrfHeaders(opts.headers); }
    opts.credentials=opts.credentials||'same-origin';
    return fetch(url,opts);
  };
  // Export/download links (/report*, /model*) and PDF viewers are navigated by
  // the browser directly, so they carry the token as a query parameter (the
  // server also accepts the HttpOnly cookie set at startup).
  function rewriteTokenLinks(root){
    (root||document).querySelectorAll('a[href]').forEach(function(a){
      var h=a.getAttribute('href')||'';
      if(h.indexOf('/model/')===0||h.indexOf('/report/')===0||h.indexOf('/report-pdf/')===0||h.indexOf('/pdf/')===0||h.indexOf('/filing-pdf/')===0){
        if(h.indexOf('token=')===-1) a.setAttribute('href',withToken(h));
      }
    });
    (root||document).querySelectorAll('[data-pdf-url]').forEach(function(el){
      var u=el.getAttribute('data-pdf-url')||'';
      // Only same-origin paths are rewritten: blob: URLs for locally uploaded
      // PDFs must stay untouched (appending a query would break them).
      if(u.charAt(0)!=='/')return;
      if(u.indexOf('token=')!==-1)return;
      var nu=withToken(u);
      el.setAttribute('data-pdf-url',nu);
      if(el.tagName==='A')el.setAttribute('href',nu);
    });
  }
  window.IDX_rewriteTokenLinks=rewriteTokenLinks;
  // Re-rewrite links when the page restored form state or a bfcache entry.
  window.addEventListener('pageshow',function(){ try { rewriteTokenLinks(document); } catch(e) {} });

  var t=localStorage.getItem('idx-theme');
  document.documentElement.dataset.theme=(t==='light')?'light':'dark';
  var tb=document.getElementById('themeBtn');
  if(tb)tb.addEventListener('click',function(){
    var n=document.documentElement.dataset.theme==='dark'?'light':'dark';
    document.documentElement.dataset.theme=n; localStorage.setItem('idx-theme',n);
  });
  document.querySelectorAll('.lang-btn').forEach(function(b){
    b.addEventListener('click',function(){
      var p=new URLSearchParams(location.search); p.set('lang',b.dataset.lang);
      location.search=p.toString();
    });
  });
  document.querySelectorAll('form[data-search-form]').forEach(function(f){
    f.addEventListener('submit',function(e){
      e.preventDefault();
      var inp=document.getElementById(f.dataset.searchForm);
      var v=inp?(inp.value||'').trim():'';
      if(v)location.href='/stock/'+encodeURIComponent(v.toUpperCase())+'?lang='+encodeURIComponent(document.documentElement.dataset.lang||'en');
    });
  });
  var mb=document.getElementById('mobileMenuBtn'), md=document.getElementById('mobileDrawer');
  if(mb&&md)mb.addEventListener('click',function(){
    var open=md.classList.toggle('is-open');
    mb.setAttribute('aria-expanded',open?'true':'false');
  });
  document.addEventListener('keydown',function(e){
    var tag=(document.activeElement&&document.activeElement.tagName)||'';
    var typing=(tag==='INPUT'||tag==='TEXTAREA'||tag==='SELECT');
    if(e.key==='Escape'&&md){ md.classList.remove('is-open'); }
    if(((e.ctrlKey||e.metaKey)&&e.key.toLowerCase()==='k')||(!typing&&e.key==='/')){
      e.preventDefault();
      var s=document.getElementById('sq')||document.getElementById('sqm');
      if(s){ s.focus(); s.select(); }
    }
  });

  // ---------- Reusable Live Search Autocomplete Widget ----------
  window.bindStockAutocomplete=function(input,menu,opts){
    if(!input||!menu)return;
    opts=opts||{};
    var timer=null, items=[], active=-1, lastQ='';
    function escH(s){ return String(s||'').replace(/&/g,'&amp;').replace(/</g,'&lt;').replace(/>/g,'&gt;').replace(/"/g,'&quot;'); }
    function currentToken(){
      var v=input.value||'';
      if(opts.multi){ var parts=v.split(','); return parts[parts.length-1].trim(); }
      return v.trim();
    }
    function close(){ menu.classList.remove('is-open'); active=-1; }
    function setActive(idx){
      var els=menu.querySelectorAll('.ac-item');
      els.forEach(function(el,i){ el.classList.toggle('is-active',i===idx); });
      active=idx;
    }
    function pick(it){
      close();
      if(opts.onSelect){ opts.onSelect(it); return; }
      var mkt=it.market||'US';
      location.href='/stock/'+encodeURIComponent(it.ticker)+'?market='+encodeURIComponent(mkt)+'&lang='+encodeURIComponent(document.documentElement.dataset.lang||'en');
    }
    function render(list){
      items=list||[];
      active=-1;
      if(!items.length){
        menu.innerHTML='<div class="ac-empty">No matching stocks found. Try ticker or company name.</div>';
        menu.classList.add('is-open');
        return;
      }
      menu.innerHTML=items.map(function(it,idx){
        var tagCls=it.is_private?'ac-tag ac-tag-priv':'ac-tag';
        var exch=it.is_private?'PRIVATE':(it.exchange||it.market||'');
        return '<button type="button" class="ac-item" data-idx="'+idx+'" role="option">'
          +'<img class="co-logo co-logo-sm" src="'+escH(it.logo)+'" alt="'+escH(it.ticker)+'">'
          +'<span class="ac-main">'
            +'<span class="ac-row1"><span class="ac-ticker">'+escH(it.ticker)+'</span></span>'
            +'<span class="ac-name">'+escH(it.name)+'</span>'
          +'</span>'
          +'<span class="ac-tags"><span class="'+tagCls+'">'+escH(exch)+'</span></span>'
        +'</button>';
      }).join('');
      menu.querySelectorAll('.ac-item').forEach(function(btn){
        btn.addEventListener('mousedown',function(e){ e.preventDefault(); pick(items[+btn.dataset.idx]); });
      });
      menu.classList.add('is-open');
    }
    function query(){
      var q=currentToken();
      if(!q){ close(); return; }
      lastQ=q;
      var url='/api/search?q='+encodeURIComponent(q);
      if(opts.marketFilter&&opts.marketFilter()){ url+='&market='+encodeURIComponent(opts.marketFilter()); }
      fetch(url).then(function(r){ return r.json(); }).then(function(d){
        if(currentToken()===lastQ) render(d);
      }).catch(function(){});
    }
    input.addEventListener('input',function(){ clearTimeout(timer); timer=setTimeout(query,110); });
    input.addEventListener('focus',function(){ if(currentToken()) query(); });
    input.addEventListener('blur',function(){ setTimeout(close,160); });
    input.addEventListener('keydown',function(e){
      if(!menu.classList.contains('is-open'))return;
      if(e.key==='ArrowDown'){ e.preventDefault(); setActive((active+1)%Math.max(items.length,1)); }
      else if(e.key==='ArrowUp'){ e.preventDefault(); setActive((active-1+items.length)%Math.max(items.length,1)); }
      else if(e.key==='Escape'){ close(); }
      else if(e.key==='Enter'&&items.length){
        var idx=active>=0?active:0;
        if(opts.multi||active>=0||items.length>0){ e.preventDefault(); pick(items[idx]); }
      }
    });
  };
  bindStockAutocomplete(document.getElementById('sq'),document.getElementById('topbarAcMenu'));
  bindStockAutocomplete(document.getElementById('sqm'),document.getElementById('mobileAcMenu'));

  // ---------- Persistent Global Job Indicator (polls /jobs/active) ----------
  (function(){
    var box=document.getElementById('jobIndicator');
    if(!box)return;
    var label=document.getElementById('jobIndicatorLabel');
    var pctEl=document.getElementById('jobIndicatorPct');
    var timer=null, lastCount=0, flashUntil=0;
    function render(jobs){
      var running=jobs.filter(function(j){ return j.status==='running'; });
      var list=running.length?running:jobs;
      if(!list.length){ box.hidden=true; box.dataset.state='idle'; lastCount=0; return; }
      var j=list[0];
      box.hidden=false;
      box.dataset.state=j.status==='running'?'running':(j.status==='failed'||j.status==='interrupted'?'error':'done');
      box.title=(j.kind||'Job')+(j.ticker?' · '+j.ticker:'')+'\n'+(j.stage||'')+(j.error?'\n'+j.error:'');
      if(label)label.textContent=(list.length>1?(list.length+' jobs · '):'')+(j.ticker?j.ticker+' · ':'')+(j.stage||j.status);
      if(pctEl)pctEl.textContent=j.status==='running'?(j.pct+'%'):(j.status==='done'?'✓':'!');
      if(j.href)box.dataset.href=j.href; else delete box.dataset.href;
      lastCount=list.length;
    }
    function poll(){
      fetch('/jobs/active',{headers:{'Accept':'application/json'}}).then(function(r){ return r.ok?r.json():null; }).then(function(d){
        if(d&&Array.isArray(d.jobs))render(d.jobs);
        var any=(d&&Array.isArray(d.jobs))?d.jobs.some(function(j){ return j.status==='running'; }):false;
        clearTimeout(timer);
        timer=setTimeout(poll, any?1200:4000);
      }).catch(function(){ clearTimeout(timer); timer=setTimeout(poll,6000); });
    }
    box.addEventListener('click',function(){
      if(box.dataset.href) location.href=box.dataset.href;
    });
    document.addEventListener('visibilitychange',function(){
      if(!document.hidden){ clearTimeout(timer); poll(); }
    });
    poll();
  })();

  // ---------- Interactive Chart Hover Crosshair (Date + Price HUD) ----------
  function bindChartHover(){
  document.querySelectorAll('.chart-stage[data-chart]').forEach(function(stage){
    var data;
    try{ data=JSON.parse(stage.dataset.chart); }catch(e){ return; }
    if(!data||!data.pts||!data.pts.length)return;
    stage.classList.add('has-xhair');
    var ov=stage.querySelector('.xhair-overlay');
    if(!ov)return;
    var xv=ov.querySelector('.xhair-v'), xh=ov.querySelector('.xhair-h'),
        dot=ov.querySelector('.xhair-dot'), tip=ov.querySelector('.xhair-tip'),
        ypill=ov.querySelector('.xhair-ypill'), xpill=ov.querySelector('.xhair-xpill');
    var ohlcEl=stage.closest('.panel')&&stage.closest('.panel').querySelector('.ohlc-strip');
    var origOhlc=ohlcEl?ohlcEl.innerHTML:'';
    function fmtP(v){
      if(!isFinite(v))return 'n/a';
      if(Math.abs(v)>=1000)return v.toLocaleString('en-US',{maximumFractionDigits:0});
      return v.toLocaleString('en-US',{minimumFractionDigits:2,maximumFractionDigits:2});
    }
    function fmtV(v){
      if(!v||!isFinite(v))return '0';
      if(v>=1e9)return (v/1e9).toFixed(2)+'B';
      if(v>=1e6)return (v/1e6).toFixed(2)+'M';
      if(v>=1e3)return (v/1e3).toFixed(1)+'K';
      return v.toFixed(0);
    }
    function updateAt(clientX){
      var rect=ov.getBoundingClientRect();
      if(rect.width<=10)return;
      var rx=clientX-rect.left;
      var sx=rx/rect.width*data.w;
      var best=data.pts[0], bestD=1e9;
      for(var i=0;i<data.pts.length;i++){
        var d=Math.abs(data.pts[i].x-sx);
        if(d<bestD){ bestD=d; best=data.pts[i]; }
      }
      var px=(best.x/data.w)*100;
      var py=(best.y/data.h)*100;
      xv.style.left=px+'%';
      xh.style.top=py+'%';
      dot.style.left=px+'%';
      dot.style.top=py+'%';
      ypill.style.top=py+'%';
      xpill.style.left=Math.max(8,Math.min(86,px))+'%';
      xpill.textContent=best.ds||best.d;
      if(data.cmp){
        var sv=Number(best.c||0), bv=Number(best.b||0), alpha=sv-bv;
        var sSign=sv>0?'+':'', bSign=bv>0?'+':'', aSign=alpha>0?'+':'';
        var sCls=sv>0.01?'up':(sv<-0.01?'down':'flat');
        var aCls=alpha>0.01?'up':(alpha<-0.01?'down':'flat');
        ypill.textContent=sSign+sv.toFixed(1)+'%';
        tip.innerHTML='<div class="xhair-tip-date">'+best.d+'</div>'
          +'<div class="xhair-tip-price">'+(data.sym||'Stock')+' <span class="'+sCls+'">'+sSign+sv.toFixed(2)+'%</span></div>'
          +'<div class="xhair-tip-sub">'+(data.bench||'Bench')+' '+bSign+bv.toFixed(2)+'% · Alpha <strong class="'+aCls+'">'+aSign+alpha.toFixed(2)+'%</strong></div>';
      } else {
        ypill.textContent=fmtP(best.c);
        var chg=best.o?(best.c-best.o)/best.o*100:0;
        var chgCls=chg>0.01?'up':(chg<-0.01?'down':'flat');
        var chgSign=chg>0?'+':'';
        tip.innerHTML='<div class="xhair-tip-date">'+best.d+'</div>'
          +'<div class="xhair-tip-price">'+fmtP(best.c)+' <span class="'+chgCls+'" style="font-size:11px">'+chgSign+chg.toFixed(2)+'%</span></div>'
          +(best.o?'<div class="xhair-tip-sub">O '+fmtP(best.o)+' · H '+fmtP(best.h)+' · L '+fmtP(best.l)+' · Vol '+fmtV(best.v)+'</div>':'');
      }
      if(px>55){ tip.style.left='12px'; tip.style.right='auto'; }
      else{ tip.style.left='auto'; tip.style.right='78px'; }
      ov.classList.add('is-visible');
      if(ohlcEl&&!data.cmp&&best.o){
        ohlcEl.innerHTML='<span>'+best.d+'</span><span>O <strong>'+fmtP(best.o)+'</strong></span><span>H <strong>'+fmtP(best.h)+'</strong></span><span>L <strong>'+fmtP(best.l)+'</strong></span><span>C <strong>'+fmtP(best.c)+'</strong></span><span>Vol <strong>'+fmtV(best.v)+'</strong></span>';
      }
    }
    stage.addEventListener('mousemove',function(e){ updateAt(e.clientX); });
    stage.addEventListener('touchmove',function(e){ if(e.touches[0])updateAt(e.touches[0].clientX); },{passive:true});
    stage.addEventListener('mouseleave',function(){
      ov.classList.remove('is-visible');
      if(ohlcEl&&origOhlc)ohlcEl.innerHTML=origOhlc;
    });
  });
  }

  // ---------- Custom Filing Upload Slots Status + Instant Local Preview ----------
  function bindFileSlots(){
  var eyeSvg='<svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" aria-hidden="true"><path d="M1 12s4-7 11-7 11 7 11 7-4 7-11 7-11-7-11-7z"/><circle cx="12" cy="12" r="3"/></svg>';
  document.querySelectorAll('.file-slot-native').forEach(function(inp){
    inp.addEventListener('change',function(){
      var slot=inp.closest('.file-slot');
      if(!slot)return;
      var nameEl=slot.querySelector('.file-slot-name');
      var badgeEl=slot.querySelector('.file-slot-badge');
      var box=slot.querySelector('.file-slot-box');
      if(inp.files&&inp.files.length){
        var f=inp.files[0];
        var kb=Math.max(1,Math.round(f.size/1024));
        var sz=kb>=1024?(kb/1024).toFixed(1)+' MB':kb+' KB';
        if(nameEl)nameEl.textContent=f.name+' · '+sz;
        if(badgeEl){ badgeEl.textContent='Selected'; badgeEl.className='badge green file-slot-badge'; }
        slot.classList.add('is-loaded');
        if(box&&window.URL&&URL.createObjectURL){
          var blobUrl=URL.createObjectURL(f);
          var btn=box.querySelector('.pdf-view-btn-slot');
          if(!btn){
            btn=document.createElement('a');
            btn.className='pdf-view-btn pdf-view-btn-slot';
            btn.target='_blank';
            btn.rel='noopener';
            btn.innerHTML=eyeSvg+'<span>View</span>';
            box.appendChild(btn);
          }
          btn.href=blobUrl;
          btn.dataset.pdfUrl=blobUrl;
          btn.dataset.pdfTitle=f.name;
          btn.title='View '+f.name;
        }
      }
    });
  });
  }

  // ---------- In-App Monochrome PDF Viewer Modal ----------
  var pdfModal=document.getElementById('pdfModal');
  var pdfFrame=document.getElementById('pdfModalFrame');
  var pdfTitle=document.getElementById('pdfModalTitle');
  var pdfOpen=document.getElementById('pdfModalOpen');
  var pdfDl=document.getElementById('pdfModalDl');
  var pdfClose=document.getElementById('pdfModalClose');
  function openPdfModal(url,title){
    if(!pdfModal||!pdfFrame)return false;
    if(pdfTitle)pdfTitle.textContent=title||'Document Preview';
    if(pdfOpen)pdfOpen.href=url;
    if(pdfDl){ pdfDl.href=url; pdfDl.setAttribute('download',title||'filing.pdf'); }
    pdfFrame.src=url;
    pdfModal.classList.add('is-open');
    document.body.style.overflow='hidden';
    return true;
  }
  function closePdfModal(){
    if(!pdfModal)return;
    pdfModal.classList.remove('is-open');
    document.body.style.overflow='';
    if(pdfFrame)pdfFrame.src='about:blank';
  }
  document.addEventListener('click',function(e){
    var a=e.target&&e.target.closest?e.target.closest('a[data-pdf-url]'):null;
    if(!a)return;
    if(e.ctrlKey||e.metaKey||e.shiftKey||e.altKey||e.button!==0)return;
    e.preventDefault();
    openPdfModal(a.dataset.pdfUrl||a.href,a.dataset.pdfTitle||a.textContent);
  });
  if(pdfClose)pdfClose.addEventListener('click',closePdfModal);
  if(pdfModal)pdfModal.addEventListener('click',function(e){ if(e.target===pdfModal)closePdfModal(); });
  document.addEventListener('keydown',function(e){
    if(e.key==='Escape'&&pdfModal&&pdfModal.classList.contains('is-open'))closePdfModal();
  });

  // ---------- Cinema-Grade Glowing-Dots Intro (Converge -> Logo #05 -> 360° Scatter Through App + Web Audio) ----------
  (function(){
    var overlay=document.getElementById('idxIntroOverlay');
    var canvas=document.getElementById('idxIntroCanvas');
    var wordmark=document.getElementById('idxIntroWordmark');
    var soundBtn=document.getElementById('introSoundBtn');
    var soundLbl=document.getElementById('introSoundLabel');
    if(!overlay||!canvas||!canvas.getContext)return;
    var ctx=canvas.getContext('2d',{alpha:true});
    if(!ctx)return;

    // Exact 4x4 Archipelago Matrix (Logo #05) — [col, row, relativeRadius]
    var LOGO_DOTS=[
      [0,0,0.32],[1,0,0.32],[2,0,0.51],[3,0,1.00],
      [0,1,0.32],[1,1,0.42],[2,1,0.75],[3,1,0.92],
      [0,2,0.60],[1,2,0.75],[2,2,0.91],[3,2,0.45],
      [0,3,0.94],[1,3,0.94],[2,3,0.40],[3,3,0.40]
    ];

    // ---- Tasteful Minimalist Web Audio Soundscape (Zero external assets, studio reverb, never overkill) ----
    var ACtx=window.AudioContext||window.webkitAudioContext;
    var audioCtx=null, masterGain=null, dryBus=null, wetBus=null, audioScheduled=false, scatterSoundPlayed=false;
    var soundPrefOn=localStorage.getItem('idx-sound')!=='off';

    function updateSoundUi(stateHint){
      if(!soundBtn||!soundLbl)return;
      if(!soundPrefOn){
        soundBtn.classList.add('is-muted');
        soundLbl.textContent='Muted';
      } else if(stateHint==='suspended'){
        soundBtn.classList.remove('is-muted');
        soundLbl.textContent='Tap for sound';
      } else {
        soundBtn.classList.remove('is-muted');
        soundLbl.textContent='Sound On';
      }
    }

    function makeReverbIR(ac,dur,decay){
      var sr=ac.sampleRate;
      var len=Math.floor(sr*dur);
      var buf=ac.createBuffer(2,len,sr);
      for(var ch=0;ch<2;ch++){
        var data=buf.getChannelData(ch);
        var prev=0;
        for(var i=0;i<len;i++){
          var env=Math.pow(1-i/len,decay);
          // Warm low-passed silky stereo room tail
          var n=(Math.random()*2-1)*env;
          prev=prev*0.72+n*0.28;
          data[i]=prev;
        }
      }
      return buf;
    }

    function makeAirBuffer(ac,dur){
      var sr=ac.sampleRate;
      var len=Math.floor(sr*dur);
      var buf=ac.createBuffer(1,len,sr);
      var data=buf.getChannelData(0);
      var b0=0,b1=0,b2=0;
      for(var i=0;i<len;i++){
        var w=Math.random()*2-1;
        b0=0.997*b0+w*0.029;
        b1=0.985*b1+w*0.032;
        b2=0.950*b2+w*0.048;
        data[i]=(b0+b1+b2+w*0.015)*0.6;
      }
      return buf;
    }

    function teardownAudio(){
      if(!audioCtx)return;
      try{
        var ac=audioCtx;
        var mg=masterGain;
        audioCtx=null; masterGain=null; dryBus=null; wetBus=null; audioScheduled=false;
        if(mg&&ac.state==='running'){
          var now=ac.currentTime;
          mg.gain.cancelScheduledValues(now);
          mg.gain.setValueAtTime(Math.max(0.0001,mg.gain.value),now);
          mg.gain.exponentialRampToValueAtTime(0.0001,now+0.18);
          setTimeout(function(){ try{ ac.close(); }catch(e){} },240);
        } else {
          try{ ac.close(); }catch(e){}
        }
      }catch(e){}
    }

    function scheduleTone(ac,freq,tOff,dur,peakGain,type){
      if(!dryBus||!wetBus)return;
      var t0=ac.currentTime+Math.max(0,tOff);
      var osc=ac.createOscillator();
      var g=ac.createGain();
      osc.type=type||'sine';
      osc.frequency.setValueAtTime(freq,t0);
      g.gain.setValueAtTime(0.0001,t0);
      g.gain.linearRampToValueAtTime(peakGain,t0+0.024);
      g.gain.exponentialRampToValueAtTime(0.0001,t0+dur);
      osc.connect(g);
      g.connect(dryBus);
      g.connect(wetBus);
      osc.start(t0);
      osc.stop(t0+dur+0.05);
    }

    function scheduleAirSweep(ac,tOff,dur,fStart,fMid,fEnd,peakGain){
      if(!dryBus||!wetBus)return;
      var t0=ac.currentTime+Math.max(0,tOff);
      var src=ac.createBufferSource();
      src.buffer=makeAirBuffer(ac,dur+0.1);
      var flt=ac.createBiquadFilter();
      flt.type='bandpass';
      flt.Q.setValueAtTime(1.35,t0);
      flt.frequency.setValueAtTime(fStart,t0);
      flt.frequency.exponentialRampToValueAtTime(fMid,t0+dur*0.58);
      flt.frequency.exponentialRampToValueAtTime(fEnd,t0+dur);
      var g=ac.createGain();
      g.gain.setValueAtTime(0.0001,t0);
      g.gain.linearRampToValueAtTime(peakGain,t0+dur*0.48);
      g.gain.exponentialRampToValueAtTime(0.0001,t0+dur);
      src.connect(flt);
      flt.connect(g);
      g.connect(dryBus);
      g.connect(wetBus);
      src.start(t0);
      src.stop(t0+dur+0.06);
    }

    function scheduleMainCue(elapsedSec){
      if(!audioCtx||audioScheduled||audioCtx.state!=='running')return;
      audioScheduled=true;
      var ac=audioCtx;
      var e=Math.max(0,elapsedSec||0);
      try{
        // 1) Gentle gathering breath & warm sub-pad (0.0s -> 1.38s)
        if(e<1.1){
          var rem=Math.max(0.3,1.36-e);
          scheduleAirSweep(ac,0,rem,150,580,240,0.046);
          var t0=ac.currentTime;
          var sub=ac.createOscillator();
          var subG=ac.createGain();
          sub.type='sine';
          sub.frequency.setValueAtTime(73.42,t0); // Warm D2 foundation
          subG.gain.setValueAtTime(0.0001,t0);
          subG.gain.linearRampToValueAtTime(0.055,t0+rem*0.85);
          subG.gain.exponentialRampToValueAtTime(0.0001,t0+rem+0.45);
          sub.connect(subG);
          subG.connect(dryBus);
          sub.start(t0);
          sub.stop(t0+rem+0.5);
        }

        // 2) Delicate crystalline droplets along ascending diagonal curve (Dmaj9 harmonic voicing)
        var chimes=[
          [0.52, 293.66, 0.015], // D4
          [0.68, 440.00, 0.017], // A4
          [0.84, 587.33, 0.019], // D5
          [0.98, 659.25, 0.020], // E5
          [1.12, 739.99, 0.021], // F#5
          [1.26, 880.00, 0.022]  // A5
        ];
        for(var ci=0;ci<chimes.length;ci++){
          var off=chimes[ci][0]-e;
          if(off>=-0.04){
            scheduleTone(ac,chimes[ci][1],Math.max(0,off),0.68,chimes[ci][2],'sine');
          }
        }

        // 3) Understated warm Logo #05 lock-in resonance chord & sheen (1.36s)
        var lockOff=1.36-e;
        if(lockOff>=-0.12){
          var lo=Math.max(0,lockOff);
          scheduleTone(ac,73.42,lo,1.25,0.060,'sine');      // D2 warm bass
          scheduleTone(ac,146.83,lo,1.15,0.036,'triangle'); // D3 warm body
          scheduleTone(ac,220.00,lo+0.02,1.05,0.026,'sine');// A3 fifth
          scheduleTone(ac,369.99,lo+0.04,0.95,0.018,'sine');// F#4 sheen
          scheduleTone(ac,1174.66,lo+0.06,0.75,0.011,'sine');// D6 crystalline top glint
        }
      }catch(err){}
    }

    function playScatterCue(){
      if(!soundPrefOn||scatterSoundPlayed||!audioCtx||audioCtx.state!=='running')return;
      scatterSoundPlayed=true;
      var ac=audioCtx;
      try{
        // Airy outward dispersion breath + 3 feather-light descending shimmer droplets
        scheduleAirSweep(ac,0,0.62,680,320,120,0.044);
        scheduleTone(ac,880.00,0.02,0.52,0.014,'sine'); // A5
        scheduleTone(ac,659.25,0.09,0.50,0.013,'sine'); // E5
        scheduleTone(ac,587.33,0.16,0.55,0.012,'sine'); // D5
      }catch(err){}
    }

    function initIntroAudio(elapsedSec){
      teardownAudio();
      scatterSoundPlayed=false;
      if(!soundPrefOn||!ACtx){ updateSoundUi(); return; }
      try{
        var ac=new ACtx();
        audioCtx=ac;
        var comp=ac.createDynamicsCompressor();
        comp.threshold.value=-18;
        comp.ratio.value=4;
        var lp=ac.createBiquadFilter();
        lp.type='lowpass';
        lp.frequency.value=2600; // Silky warm institutional top-end roll-off
        masterGain=ac.createGain();
        masterGain.gain.setValueAtTime(0.92,ac.currentTime);
        dryBus=ac.createGain();
        dryBus.gain.setValueAtTime(0.72,ac.currentTime);
        wetBus=ac.createGain();
        wetBus.gain.setValueAtTime(0.36,ac.currentTime);
        var conv=ac.createConvolver();
        conv.buffer=makeReverbIR(ac,1.45,2.7);
        dryBus.connect(lp);
        wetBus.connect(conv);
        conv.connect(lp);
        lp.connect(comp);
        comp.connect(masterGain);
        masterGain.connect(ac.destination);

        if(ac.state==='running'){
          updateSoundUi('running');
          scheduleMainCue(elapsedSec);
        } else {
          updateSoundUi('suspended');
          ac.resume().then(function(){
            if(audioCtx===ac&&ac.state==='running'&&running){
              updateSoundUi('running');
              var curT=startMs?((performance.now()-startMs)/1000):0;
              scheduleMainCue(curT);
            }
          }).catch(function(){ updateSoundUi('suspended'); });
        }
      }catch(e){ updateSoundUi(); }
    }

    if(soundBtn){
      soundBtn.addEventListener('click',function(e){
        e.preventDefault();
        e.stopPropagation();
        if(soundPrefOn&&audioCtx&&audioCtx.state==='suspended'){
          audioCtx.resume().then(function(){
            updateSoundUi('running');
            var curT=startMs?((performance.now()-startMs)/1000):0;
            scheduleMainCue(curT);
          }).catch(function(){});
          return;
        }
        soundPrefOn=!soundPrefOn;
        try{ localStorage.setItem('idx-sound',soundPrefOn?'on':'off'); }catch(err){}
        if(soundPrefOn){
          var curT2=startMs?((performance.now()-startMs)/1000):0;
          initIntroAudio(curT2);
        } else {
          teardownAudio();
          updateSoundUi();
        }
        window.dispatchEvent(new CustomEvent('idx-sound-changed',{detail:soundPrefOn?'on':'off'}));
      });
    }

    // ---- Particle & Scatter Engine ----
    var rafId=0, running=false, scattering=false, startMs=0, scatterStartMs=0, scatterDur=0.98;
    var W=0, H=0, DPR=1, CX=0, CY=0, LOGO_SIZE=120, MAX_R=15;
    var heroPts=[], sparks=[], ambient=[], pulses=[], scatterShards=[];
    var sprCore=null, sprHalo=null, sprTheme='';

    function makeDiscSprite(size,rgb,kind){
      var c=document.createElement('canvas');
      c.width=size; c.height=size;
      var g=c.getContext('2d');
      var h=size*0.5;
      var gr=g.createRadialGradient(h,h,0,h,h,h);
      if(kind==='halo'){
        gr.addColorStop(0,'rgba('+rgb+',0.78)');
        gr.addColorStop(0.28,'rgba('+rgb+',0.32)');
        gr.addColorStop(0.62,'rgba('+rgb+',0.09)');
        gr.addColorStop(1,'rgba('+rgb+',0)');
      } else {
        gr.addColorStop(0,'rgba('+rgb+',1)');
        gr.addColorStop(0.78,'rgba('+rgb+',0.98)');
        gr.addColorStop(0.92,'rgba('+rgb+',0.65)');
        gr.addColorStop(1,'rgba('+rgb+',0)');
      }
      g.fillStyle=gr;
      g.fillRect(0,0,size,size);
      return c;
    }

    function ensureSprites(isLight){
      var key=isLight?'L':'D';
      if(sprTheme===key&&sprCore&&sprHalo)return;
      sprTheme=key;
      var rgb=isLight?'18,20,24':'244,247,250';
      var haloRgb=isLight?'36,42,52':'255,255,255';
      sprCore=makeDiscSprite(64,rgb,'core');
      sprHalo=makeDiscSprite(96,haloRgb,'halo');
    }

    function easeOutQuint(t){ return 1-Math.pow(1-t,5); }
    function easeOutCubic(t){ return 1-Math.pow(1-t,3); }
    function easeInOutCubic(t){ return t<0.5?4*t*t*t:1-Math.pow(-2*t+2,3)/2; }

    function randSeed(i){
      var x=Math.sin(i*12.9898+78.233)*43758.5453;
      return x-Math.floor(x);
    }

    function layoutIntro(){
      DPR=Math.min(window.devicePixelRatio||1,2);
      W=window.innerWidth;
      H=window.innerHeight;
      canvas.width=Math.max(1,Math.floor(W*DPR));
      canvas.height=Math.max(1,Math.floor(H*DPR));
      ctx.setTransform(DPR,0,0,DPR,0,0);
      CX=W*0.5;
      CY=H*0.43;
      LOGO_SIZE=Math.min(136,Math.max(92,Math.min(W,H)*0.165));
      var step=LOGO_SIZE/3;
      MAX_R=step*0.415;
      if(wordmark){
        wordmark.style.top=Math.round(CY+LOGO_SIZE*0.5+30)+'px';
      }
    }

    function buildParticles(){
      layoutIntro();
      var step=LOGO_SIZE/3;
      var diag=Math.hypot(W,H);
      heroPts=[];
      sparks=[];
      ambient=[];
      pulses=[];
      scatterShards=[];

      for(var i=0;i<LOGO_DOTS.length;i++){
        var d=LOGO_DOTS[i];
        var col=d[0], row=d[1], wgt=d[2];
        var tx=CX+(col-1.5)*step;
        var ty=CY+(row-1.5)*step;
        var tr=Math.max(2.2,wgt*MAX_R);
        var diagNorm=(col+(3-row))/6;
        var baseAng=(i/LOGO_DOTS.length)*Math.PI*2+0.38+randSeed(i*7+1)*0.34;
        var dist=diag*(0.40+randSeed(i*13+3)*0.26);
        var sx=CX+Math.cos(baseAng)*dist;
        var sy=CY+Math.sin(baseAng)*dist;
        var swirl=(i%2===0?1:-1)*(0.18+randSeed(i*19+5)*0.16);
        var mx=(sx+tx)*0.5-(ty-sy)*swirl;
        var my=(sy+ty)*0.5+(tx-sx)*swirl;
        heroPts.push({
          col:col, row:row, wgt:wgt, diag:diagNorm,
          sx:sx, sy:sy, mx:mx, my:my, tx:tx, ty:ty, tr:tr,
          curX:sx, curY:sy, curR:1.6,
          tStart:0.04+diagNorm*0.16,
          tEnd:1.06+diagNorm*0.30,
          locked:false, flash:0, trail:[],
          // Outward scatter trajectory fields populated at scatter onset
          scStartX:tx, scStartY:ty, scEndX:tx, scEndY:ty, scCtrlX:tx, scCtrlY:ty, scDelay:0
        });

        // 7 glowing satellite fusion dots per target dot coming from everywhere
        for(var k=0;k<7;k++){
          var sid=i*17+k*31+9;
          var ang=randSeed(sid)*Math.PI*2;
          var sdist=diag*(0.34+randSeed(sid+2)*0.42);
          var ssx=CX+Math.cos(ang)*sdist;
          var ssy=CY+Math.sin(ang)*sdist;
          var sw2=(k%2===0?1:-1)*(0.14+randSeed(sid+4)*0.24);
          var smx=(ssx+tx)*0.5-(ty-ssy)*sw2;
          var smy=(ssy+ty)*0.5+(tx-ssx)*sw2;
          sparks.push({
            targetIdx:i,
            sx:ssx, sy:ssy, mx:smx, my:smy, tx:tx, ty:ty,
            r:1.05+randSeed(sid+6)*1.85,
            tStart:randSeed(sid+8)*0.28,
            tEnd:0.86+diagNorm*0.28+randSeed(sid+10)*0.24,
            fused:false, trail:[]
          });
        }
      }

      // 220 glowing ambient field dots scattered across the entire screen
      for(var a=0;a<220;a++){
        var aid=a*23+101;
        var ax=randSeed(aid)*W;
        var ay=randSeed(aid+1)*H;
        var angA=Math.atan2(CY-ay,CX-ax);
        var spd=16+randSeed(aid+2)*48;
        ambient.push({
          x0:ax, y0:ay,
          vx:Math.cos(angA)*spd,
          vy:Math.sin(angA)*spd,
          outAng:Math.atan2(ay-CY,ax-CX)+(randSeed(aid+7)-0.5)*0.45,
          outDist:85+randSeed(aid+8)*260,
          r:0.75+randSeed(aid+3)*1.65,
          phase:randSeed(aid+4)*Math.PI*2,
          freq:2.0+randSeed(aid+5)*3.4,
          glow:randSeed(aid+6)>0.72?1:0.35
        });
      }
    }

    function qBez(t,p0,p1,p2){
      var u=1-t;
      return u*u*p0+2*u*t*p1+t*t*p2;
    }

    function cleanupIntro(){
      running=false;
      scattering=false;
      if(rafId){ cancelAnimationFrame(rafId); rafId=0; }
      ctx.clearRect(0,0,W,H);
      document.documentElement.classList.remove('intro-active');
      overlay.classList.remove('is-canvas-ready','is-wordmark-on','is-scattering','is-passthrough');
      teardownAudio();
    }

    function enterScatter(fast){
      if(!running||scattering)return;
      scattering=true;
      scatterStartMs=performance.now();
      scatterDur=fast?0.52:1.02;
      try{ sessionStorage.setItem('idx-intro-seen','1'); }catch(e){}
      overlay.classList.add('is-scattering');
      playScatterCue();

      // Build graceful 360-degree outward scatter trajectories from EVERY dot's current live position
      var diag=Math.hypot(W,H);
      scatterShards=[];
      for(var i=0;i<heroPts.length;i++){
        var hp=heroPts[i];
        hp.scStartX=hp.curX||hp.tx;
        hp.scStartY=hp.curY||hp.ty;
        hp.trail=[];
        var radAng=Math.atan2(hp.scStartY-CY,hp.scStartX-CX);
        if(!isFinite(radAng))radAng=i*0.39;
        var outAng=radAng+(randSeed(i*41+7)-0.5)*0.48;
        var outDist=diag*(0.30+randSeed(i*53+11)*0.34);
        hp.scEndX=hp.scStartX+Math.cos(outAng)*outDist;
        hp.scEndY=hp.scStartY+Math.sin(outAng)*outDist;
        var curl=(i%2===0?1:-1)*(0.12+randSeed(i*61+3)*0.16);
        hp.scCtrlX=(hp.scStartX+hp.scEndX)*0.5-(hp.scEndY-hp.scStartY)*curl;
        hp.scCtrlY=(hp.scStartY+hp.scEndY)*0.5+(hp.scEndX-hp.scStartX)*curl;
        hp.scDelay=randSeed(i*29+5)*(fast?0.04:0.12);

        // Emit a crisp pulse wave from the hero curve dots on release
        if(hp.wgt>=0.70&&!fast){
          pulses.push({x:hp.scStartX,y:hp.scStartY,r0:hp.tr,age:0});
        }

        // 6 luminous micro-dots bursting out of each Logo #05 dot across the entire screen
        var shardCount=hp.wgt>=0.65?7:5;
        for(var k=0;k<shardCount;k++){
          var sid=i*71+k*37+19;
          var sAng=outAng+(randSeed(sid)-0.5)*1.65;
          var sDist=diag*(0.18+randSeed(sid+2)*0.46);
          var ex=hp.scStartX+Math.cos(sAng)*sDist;
          var ey=hp.scStartY+Math.sin(sAng)*sDist;
          var sCurl=(k%2===0?1:-1)*(0.10+randSeed(sid+4)*0.22);
          scatterShards.push({
            sx:hp.scStartX, sy:hp.scStartY,
            cx:(hp.scStartX+ex)*0.5-(ey-hp.scStartY)*sCurl,
            cy:(hp.scStartY+ey)*0.5+(ex-hp.scStartX)*sCurl,
            ex:ex, ey:ey,
            r:1.0+randSeed(sid+6)*(1.2+hp.wgt*2.0),
            delay:randSeed(sid+8)*(fast?0.04:0.14),
            trail:[]
          });
        }
      }
    }

    function renderIntro(ts){
      if(!running)return;
      if(!startMs)startMs=ts;
      var t=(ts-startMs)/1000;
      var isLight=document.documentElement.dataset.theme==='light';
      ensureSprites(isLight);
      var rgb=isLight?'22,25,30':'242,245,250';

      // Clear alpha canvas every frame so background can dissolve seamlessly through the live app
      ctx.clearRect(0,0,W,H);

      var scatterP=0;
      var bgAlpha=1.0;
      if(scattering){
        scatterP=Math.min(1,Math.max(0,(ts-scatterStartMs)/(scatterDur*1000)));
        // Backdrop dissolves smoothly from 1.0 -> 0.0 while glowing dots are actively scattering across the live app!
        var bgT=Math.min(1,Math.max(0,(scatterP-0.06)/0.64));
        bgAlpha=1.0-easeInOutCubic(bgT);
        if(scatterP>=0.36&&!overlay.classList.contains('is-passthrough')){
          overlay.classList.add('is-passthrough');
          document.documentElement.classList.remove('intro-active');
          overlay.style.display='flex';
        }
        if(scatterP>=1.0){
          overlay.style.display='';
          cleanupIntro();
          return;
        }
      }

      // Paint controllable obsidian/light backdrop (dissolves cleanly through the app during scatter!)
      if(bgAlpha>0.004){
        ctx.globalAlpha=bgAlpha;
        ctx.fillStyle=isLight?'#e9ecef':'#030405';
        ctx.fillRect(0,0,W,H);
        // Subtle atmospheric center glow
        var centerGlow=Math.min(1,Math.max(0,(t-0.35)/0.95))*bgAlpha;
        if(centerGlow>0.01){
          var cg=ctx.createRadialGradient(CX,CY,0,CX,CY,LOGO_SIZE*2.5);
          cg.addColorStop(0,'rgba('+rgb+','+(isLight?0.065*centerGlow:0.105*centerGlow).toFixed(3)+')');
          cg.addColorStop(0.45,'rgba('+rgb+','+(isLight?0.02*centerGlow:0.035*centerGlow).toFixed(3)+')');
          cg.addColorStop(1,'rgba(0,0,0,0)');
          ctx.fillStyle=cg;
          ctx.beginPath();
          ctx.arc(CX,CY,LOGO_SIZE*2.5,0,Math.PI*2);
          ctx.fill();
        }
      }
      if(!overlay.classList.contains('is-canvas-ready')){
        overlay.classList.add('is-canvas-ready');
      }

      // 1) Ambient glowing field dots (gently expand outward & blend into live halftone wave on scatter)
      var pullPhase=t<1.45?easeInOutCubic(Math.min(1,t/1.45)):(1.0-(t-1.45)*0.22);
      var ambScatterEase=scattering?easeOutCubic(scatterP):0;
      var ambFade=scattering?Math.max(0,1-Math.pow(scatterP,1.35)):1;
      if(ambFade>0.01){
        for(var ai=0;ai<ambient.length;ai++){
          var am=ambient[ai];
          var ax=am.x0+am.vx*pullPhase*0.65+Math.cos(am.outAng)*am.outDist*ambScatterEase;
          var ay=am.y0+am.vy*pullPhase*0.65+Math.sin(am.outAng)*am.outDist*ambScatterEase;
          var tw=0.5+0.5*Math.sin(t*am.freq+am.phase);
          var fadeIn=Math.min(1,t/0.35);
          var aAlpha=(0.14+tw*0.56)*fadeIn*ambFade;
          var ar=am.r*(0.85+tw*0.38)*(1-ambScatterEase*0.25);
          if(am.glow>0.5&&tw>0.55){
            var agr=ar*4.0;
            ctx.globalAlpha=aAlpha*0.40;
            ctx.drawImage(sprHalo,ax-agr,ay-agr,agr*2,agr*2);
          }
          ctx.globalAlpha=aAlpha;
          ctx.drawImage(sprCore,ax-ar,ay-ar,ar*2,ar*2);
        }
      }

      // 2) Converging satellite fusion sparks (pre-scatter only)
      if(!scattering){
        for(var si=0;si<sparks.length;si++){
          var sp=sparks[si];
          if(t<sp.tStart)continue;
          var u=(t-sp.tStart)/Math.max(0.05,sp.tEnd-sp.tStart);
          if(u>=1){
            if(!sp.fused){
              sp.fused=true;
              if(heroPts[sp.targetIdx])heroPts[sp.targetIdx].flash=Math.min(1.2,heroPts[sp.targetIdx].flash+0.26);
            }
            continue;
          }
          var e=easeOutQuint(u);
          var sx=qBez(e,sp.sx,sp.mx,sp.tx);
          var sy=qBez(e,sp.sy,sp.my,sp.ty);
          sp.trail.push([sx,sy]);
          if(sp.trail.length>7)sp.trail.shift();

          var fadeEdge=Math.min(1,u*5)*Math.min(1,(1-u)*4.2);
          for(var ti=0;ti<sp.trail.length-1;ti++){
            var tp=sp.trail[ti];
            var frac=(ti+1)/sp.trail.length;
            var tr2=sp.r*frac*0.82;
            ctx.globalAlpha=fadeEdge*frac*0.32;
            ctx.drawImage(sprCore,tp[0]-tr2,tp[1]-tr2,tr2*2,tr2*2);
          }
          var hr=sp.r*3.8;
          ctx.globalAlpha=fadeEdge*0.58;
          ctx.drawImage(sprHalo,sx-hr,sy-hr,hr*2,hr*2);
          ctx.globalAlpha=fadeEdge*0.95;
          ctx.drawImage(sprCore,sx-sp.r,sy-sp.r,sp.r*2,sp.r*2);
        }

        // 3) Subtle geometric telemetry filaments briefly linking arriving dots
        if(t>0.55&&t<1.65){
          var netFade=Math.min(1,(t-0.55)/0.35)*Math.min(1,(1.65-t)/0.40);
          ctx.globalAlpha=1;
          ctx.lineWidth=0.75;
          for(var f1=0;f1<heroPts.length;f1++){
            var pA=heroPts[f1];
            if(pA.trail.length===0)continue;
            var lastA=pA.trail[pA.trail.length-1];
            for(var f2=f1+1;f2<heroPts.length;f2++){
              var pB=heroPts[f2];
              if(Math.abs(pA.col-pB.col)+Math.abs(pA.row-pB.row)!==1)continue;
              if(pB.trail.length===0)continue;
              var lastB=pB.trail[pB.trail.length-1];
              var dAB=Math.hypot(lastA[0]-lastB[0],lastA[1]-lastB[1]);
              if(dAB<LOGO_SIZE*0.72){
                var la=(1-dAB/(LOGO_SIZE*0.72))*0.15*netFade;
                ctx.strokeStyle='rgba('+rgb+','+la.toFixed(3)+')';
                ctx.beginPath();
                ctx.moveTo(lastA[0],lastA[1]);
                ctx.lineTo(lastB[0],lastB[1]);
                ctx.stroke();
              }
            }
          }
        }
      }

      // 4) Expanding lock-in & release light rings
      for(var pi=pulses.length-1;pi>=0;pi--){
        var pl=pulses[pi];
        pl.age+=0.038;
        if(pl.age>=1){ pulses.splice(pi,1); continue; }
        var pr=pl.r0+easeOutQuint(pl.age)*pl.r0*2.8;
        ctx.globalAlpha=(1-pl.age)*(isLight?0.30:0.44);
        ctx.strokeStyle='rgba('+rgb+',1)';
        ctx.lineWidth=1.15*(1-pl.age*0.5);
        ctx.beginPath();
        ctx.arc(pl.x,pl.y,pr,0,Math.PI*2);
        ctx.stroke();
      }

      // 5) Scatter Shards erupting outward from Logo #05 directly across the emerging live app!
      if(scattering){
        for(var qi=0;qi<scatterShards.length;qi++){
          var sh=scatterShards[qi];
          var su=Math.min(1,Math.max(0,(scatterP-sh.delay)/Math.max(0.15,1-sh.delay)));
          if(su<=0||su>=1)continue;
          var se=easeOutCubic(su);
          var qx=qBez(se,sh.sx,sh.cx,sh.ex);
          var qy=qBez(se,sh.sy,sh.cy,sh.ey);
          sh.trail.push([qx,qy]);
          if(sh.trail.length>6)sh.trail.shift();
          var sAlpha=Math.min(1,su*7)*Math.pow(1-su,1.45);
          var sr=sh.r*(1-su*0.42);
          for(var st=0;st<sh.trail.length-1;st++){
            var stp=sh.trail[st];
            var sf=(st+1)/sh.trail.length;
            var str=sr*sf*0.75;
            ctx.globalAlpha=sAlpha*sf*0.30;
            ctx.drawImage(sprCore,stp[0]-str,stp[1]-str,str*2,str*2);
          }
          var shr=sr*3.8;
          ctx.globalAlpha=sAlpha*(isLight?0.42:0.65);
          ctx.drawImage(sprHalo,qx-shr,qy-shr,shr*2,shr*2);
          ctx.globalAlpha=sAlpha*0.95;
          ctx.drawImage(sprCore,qx-sr,qy-sr,sr*2,sr*2);
        }
      }

      // 6) The 16 Hero Archipelago Matrix Dots (Converging -> Locked Logo #05 -> 360° Scatter Outward!)
      var sheenPos=(t-1.38)/0.68;
      for(var hi=0;hi<heroPts.length;hi++){
        var hp=heroPts[hi];
        if(!scattering){
          if(t<hp.tStart)continue;
          var u2=Math.min(1,(t-hp.tStart)/Math.max(0.05,hp.tEnd-hp.tStart));
          var e2=easeOutQuint(u2);
          var hx=qBez(e2,hp.sx,hp.mx,hp.tx);
          var hy=qBez(e2,hp.sy,hp.my,hp.ty);
          hp.curX=hx; hp.curY=hy;
          hp.trail.push([hx,hy]);
          if(hp.trail.length>8)hp.trail.shift();

          if(u2>=0.985&&!hp.locked){
            hp.locked=true;
            hp.flash=Math.max(hp.flash,0.95);
            if(hp.wgt>=0.55){
              pulses.push({x:hp.tx,y:hp.ty,r0:hp.tr,age:0});
            }
          }
          hp.flash*=0.90;

          if(u2<0.97){
            var trailFade=Math.min(1,(1-u2)*6);
            for(var k2=0;k2<hp.trail.length-1;k2++){
              var pt=hp.trail[k2];
              var fr=(k2+1)/hp.trail.length;
              var rTrail=(1.4+hp.tr*0.42)*fr;
              ctx.globalAlpha=trailFade*fr*0.34;
              ctx.drawImage(sprCore,pt[0]-rTrail,pt[1]-rTrail,rTrail*2,rTrail*2);
            }
          }

          var curR=1.6+(hp.tr-1.6)*Math.pow(e2,1.6);
          var sheenBoost=0;
          if(sheenPos>-0.25&&sheenPos<1.35){
            var sd=Math.abs(hp.diag-sheenPos);
            if(sd<0.28){ sheenBoost=Math.pow(1-sd/0.28,2); }
          }
          curR*=(1+hp.flash*0.14+sheenBoost*0.14);
          hp.curR=curR;

          var haloStrength=(u2<0.98?0.78:0.24+hp.wgt*0.20)+hp.flash*0.62+sheenBoost*0.68;
          var haloR=curR*(2.4+hp.flash*1.6+sheenBoost*1.4);
          ctx.globalAlpha=Math.min(0.85,haloStrength*(isLight?0.45:0.78));
          ctx.drawImage(sprHalo,hx-haloR,hy-haloR,haloR*2,haloR*2);

          var baseOp=u2<0.98?Math.min(1,u2*4+0.3):(0.58+hp.wgt*0.42);
          ctx.globalAlpha=Math.min(1,baseOp+sheenBoost*0.35+hp.flash*0.25);
          ctx.drawImage(sprCore,hx-curR,hy-curR,curR*2,curR*2);
        } else {
          // Scatter outward across the emerging live workspace!
          var hu=Math.min(1,Math.max(0,(scatterP-hp.scDelay)/Math.max(0.18,1-hp.scDelay)));
          var he=easeOutCubic(hu);
          var ox=qBez(he,hp.scStartX,hp.scCtrlX,hp.scEndX);
          var oy=qBez(he,hp.scStartY,hp.scCtrlY,hp.scEndY);
          hp.trail.push([ox,oy]);
          if(hp.trail.length>7)hp.trail.shift();

          // Smoothly shrink Logo #05 dot into a fine luminous halftone spark as it scatters into the app
          var outR=Math.max(1.2,hp.tr*(1-he*0.72));
          var outAlpha=Math.pow(Math.max(0,1-hu),1.35);
          if(outAlpha<=0.01)continue;

          for(var kt=0;kt<hp.trail.length-1;kt++){
            var otp=hp.trail[kt];
            var ofr=(kt+1)/hp.trail.length;
            var otr=outR*ofr*0.8;
            ctx.globalAlpha=outAlpha*ofr*0.34;
            ctx.drawImage(sprCore,otp[0]-otr,otp[1]-otr,otr*2,otr*2);
          }
          var ohr=outR*(3.2+he*1.4);
          ctx.globalAlpha=outAlpha*(isLight?0.44:0.72);
          ctx.drawImage(sprHalo,ox-ohr,oy-ohr,ohr*2,ohr*2);
          ctx.globalAlpha=outAlpha;
          ctx.drawImage(sprCore,ox-outR,oy-outR,outR*2,outR*2);
        }
      }

      // Reveal crisp "IDX Research" wordmark once dots converge
      if(!scattering&&t>=1.28&&!overlay.classList.contains('is-wordmark-on')){
        overlay.classList.add('is-wordmark-on');
      }

      // Trigger seamless 360° scatter-through-the-app transition (NO flat fade-out!)
      if(!scattering&&t>=2.28){
        enterScatter(false);
      }

      if(running){
        rafId=requestAnimationFrame(renderIntro);
      }
    }

    function startIntro(){
      var reduced=window.matchMedia&&window.matchMedia('(prefers-reduced-motion: reduce)').matches;
      soundPrefOn=localStorage.getItem('idx-sound')!=='off';
      overlay.style.display='';
      document.documentElement.classList.add('intro-active');
      overlay.classList.remove('is-canvas-ready','is-wordmark-on','is-scattering','is-passthrough');
      if(rafId){ cancelAnimationFrame(rafId); rafId=0; }
      running=true;
      scattering=false;
      startMs=0;
      buildParticles();
      initIntroAudio(0);
      if(reduced){
        heroPts.forEach(function(hp){ hp.tStart=0; hp.tEnd=0.01; hp.locked=true; hp.curX=hp.tx; hp.curY=hp.ty; });
        sparks=[];
        overlay.classList.add('is-wordmark-on');
        renderIntro(performance.now()+1800);
        setTimeout(function(){ cleanupIntro(); },480);
        return;
      }
      rafId=requestAnimationFrame(renderIntro);
    }

    window.IDXReplayIntro=startIntro;
    overlay.addEventListener('click',function(){ enterScatter(true); });
    document.addEventListener('keydown',function(e){
      if(e.key==='Escape'&&running)enterScatter(true);
    });
    window.addEventListener('resize',function(){ if(running)layoutIntro(); },{passive:true});

    if(document.documentElement.classList.contains('intro-active')){
      startIntro();
    }
  })();


  // ---------- Customizable Watchlist (Search to Add + Hover to Remove) ----------
  function bindWatchlist(){
  (function(){
    var wlInp=document.getElementById('wlSearchInput');
    var wlMenu=document.getElementById('wlAcMenu');
    var langParam=document.documentElement.dataset.lang||'en';
    function escH(s){ return String(s||'').replace(/&/g,'&amp;').replace(/</g,'&lt;').replace(/>/g,'&gt;').replace(/"/g,'&quot;'); }
    function fmtPct(v){
      if(v===null||v===undefined||!isFinite(v))return 'n/a';
      return (v*100).toFixed(1)+'%';
    }
    function fmtPrice(v){
      if(v===null||v===undefined||!isFinite(v))return 'n/a';
      return Number(v).toLocaleString('en-US',{minimumFractionDigits:2,maximumFractionDigits:2});
    }
    function syncEmptyState(container){
      if(!container)return;
      var items=container.querySelectorAll('[data-watch-ticker]');
      var emp=container.querySelector('.wl-empty');
      if(items.length===0&&!emp){
        var d=document.createElement('div');
        d.className='wl-empty';
        d.textContent='Watchlist is empty. Use the search box above to add stocks.';
        container.appendChild(d);
      } else if(items.length>0&&emp){
        emp.remove();
      }
    }
    if(wlInp&&wlMenu&&window.bindStockAutocomplete){
      window.bindStockAutocomplete(wlInp,wlMenu,{
        onSelect:function(it){
          wlInp.value='';
          var ticker=(it.ticker||'').toUpperCase();
          var market=(it.market==='IDX')?'IDX':'US';
          if(!ticker)return;
          window.IDX_fetch('/api/watchlist/add',{
            method:'POST',
            headers:{'Content-Type':'application/json'},
            body:JSON.stringify({ticker:ticker,market:market})
          }).then(function(r){ return r.json(); }).then(function(d){
            if(!d||!d.ok)return;
            var mode=wlInp.dataset.wlMode||'pills';
            var listEl=document.getElementById('watchlistItems');
            if(!listEl)return;
            var existing=listEl.querySelector('[data-watch-ticker="'+d.ticker+'"]');
            if(existing){
              existing.style.outline='1px solid var(--ice)';
              setTimeout(function(){ existing.style.outline=''; },700);
              return;
            }
            var emp=listEl.querySelector('.wl-empty');
            if(emp)emp.remove();
            var pct=d.change_pct;
            var up=pct!==null&&pct!==undefined&&pct>=0;
            if(mode==='pills'){
              var wrap=document.createElement('div');
              wrap.className='watch-pill-item';
              wrap.dataset.watchTicker=d.ticker;
              wrap.innerHTML='<a class="watch-pill" href="/stock/'+encodeURIComponent(d.ticker)+'?market='+encodeURIComponent(d.market)+'&lang='+encodeURIComponent(langParam)+'">'
                +'<span class="watch-pill-left"><img class="co-logo co-logo-xs" src="/api/logo/'+encodeURIComponent(d.ticker)+'" alt="'+escH(d.ticker)+'"><span>'+escH(d.ticker)+'</span></span>'
                +'<span class="'+(up?'watch-pill-delta-up':'watch-pill-delta-down')+'">'+fmtPct(pct)+'</span></a>'
                +'<button type="button" class="watch-rm-btn" data-watch-rm="'+escH(d.ticker)+'" aria-label="Remove '+escH(d.ticker)+'" title="Remove '+escH(d.ticker)+' from watchlist">&times;</button>';
              listEl.appendChild(wrap);
            } else {
              var row=document.createElement('div');
              row.className='watchrow';
              row.dataset.watchTicker=d.ticker;
              var chgHtml=(pct===null||pct===undefined)?'n/a':'<span class="'+(up?'up':'down')+' stat-nums">'+(pct>0?'+':'')+(pct*100).toFixed(2)+'%</span>';
              row.innerHTML='<a class="co-cell" href="/stock/'+encodeURIComponent(d.ticker)+'?market='+encodeURIComponent(d.market)+'&lang='+encodeURIComponent(langParam)+'">'
                +'<img class="co-logo co-logo-xs" src="/api/logo/'+encodeURIComponent(d.ticker)+'" alt="'+escH(d.ticker)+'">'
                +'<span class="ticker">'+escH(d.ticker)+'</span></a>'
                +'<span class="wr-main"><span class="wr-name">'+escH(d.name||d.ticker)+'</span></span>'
                +'<span class="wr-vals"><span class="stat-nums">'+fmtPrice(d.price)+'</span> <span class="muted xs">'+escH(d.currency||'')+'</span><br>'+chgHtml+'</span>'
                +'<button type="button" class="watch-rm-btn" data-watch-rm="'+escH(d.ticker)+'" aria-label="Remove '+escH(d.ticker)+'" title="Remove '+escH(d.ticker)+' from watchlist">&times;</button>';
              listEl.appendChild(row);
            }
          }).catch(function(){});
        }
      });
    }
    document.addEventListener('click',function(e){
      var rm=e.target&&e.target.closest?e.target.closest('.watch-rm-btn'):null;
      if(!rm)return;
      e.preventDefault();
      e.stopPropagation();
      var ticker=rm.dataset.watchRm;
      if(!ticker)return;
      var item=rm.closest('[data-watch-ticker]');
      var listEl=item&&item.parentElement;
      if(item)item.remove();
      syncEmptyState(listEl);
      window.IDX_fetch('/api/watchlist/remove',{
        method:'POST',
        headers:{'Content-Type':'application/json'},
        body:JSON.stringify({ticker:ticker})
      }).catch(function(){});
    });
  })();
  }

  // ---------- Customizable Workspace Boxes Engine (Drag, Swap, Presets, Add/Hide · SQLite + localStorage) ----------
  function bindWorkspace(){
  (function(){
    var KEY='idx-hidden-widgets';
    var LAYOUT_KEY='idx-workspace-layout';
    var PRESET_KEY='idx-workspace-preset';
    var DEFAULT_LAYOUT={
      left:[['overview'],['heatmap','capital'],['fin_flow','rsi'],['financials'],['peers'],['dcf_sandbox'],['layer2','layer3'],['exec_summary']],
      right:[['watchlist'],['thesis_notes'],['layers_donut'],['ai_assistant'],['upload'],['news']]
    };
    var ALL_WIDGET_IDS=['overview','heatmap','capital','fin_flow','rsi','financials','peers','dcf_sandbox','layer2','layer3','exec_summary','watchlist','thesis_notes','layers_donut','ai_assistant','upload','news'];
    var RIGHT_DEFAULT_SET={watchlist:1,thesis_notes:1,layers_donut:1,ai_assistant:1,upload:1,news:1};
    var PRESETS={
      full:{
        name:'Full Terminal',
        desc:'All 17 charts, statements, DCF, filings, AI & news.',
        hidden:[],
        layout:DEFAULT_LAYOUT
      },
      stock_reader:{
        name:'Stock Reader (Price & News)',
        desc:'Clean price action, RSI, activity heatmap, watchlist, notes & news.',
        hidden:['capital','fin_flow','financials','peers','dcf_sandbox','layer2','layer3','exec_summary','layers_donut','ai_assistant','upload'],
        layout:{
          left:[['overview'],['rsi','heatmap'],['peers'],['financials'],['capital','fin_flow'],['dcf_sandbox'],['layer2','layer3'],['exec_summary']],
          right:[['watchlist'],['news'],['thesis_notes'],['ai_assistant'],['layers_donut'],['upload']]
        }
      },
      tech_numbers:{
        name:'Technical & Numbers Analyst',
        desc:'Charts, RSI, heatmap, financials, multiples & live DCF valuation.',
        hidden:['layer2','layer3','exec_summary','layers_donut','ai_assistant','upload','news','thesis_notes'],
        layout:{
          left:[['overview'],['rsi','heatmap'],['fin_flow','capital'],['financials'],['peers'],['dcf_sandbox'],['layer2','layer3'],['exec_summary']],
          right:[['watchlist'],['thesis_notes'],['layers_donut'],['ai_assistant'],['upload'],['news']]
        }
      },
      fundamental:{
        name:'Fundamental Deep-Dive',
        desc:'Financials, DCF sandbox, peers, MD&A, ESG, executive summary & filing AI.',
        hidden:['heatmap','rsi','news'],
        layout:{
          left:[['overview'],['financials'],['dcf_sandbox'],['peers'],['layer2','layer3'],['exec_summary'],['fin_flow','capital'],['heatmap','rsi']],
          right:[['watchlist'],['thesis_notes'],['ai_assistant'],['layers_donut'],['upload'],['news']]
        }
      },
      exec_minimal:{
        name:'Executive Brief (Minimal)',
        desc:'Focused 1-screen decision view: chart, summary, peers, AI & notes.',
        hidden:['heatmap','capital','fin_flow','rsi','financials','dcf_sandbox','layer2','layer3','layers_donut','upload','news'],
        layout:{
          left:[['overview'],['exec_summary'],['peers'],['financials'],['dcf_sandbox'],['heatmap','capital'],['fin_flow','rsi'],['layer2','layer3']],
          right:[['watchlist'],['thesis_notes'],['ai_assistant'],['layers_donut'],['upload'],['news']]
        }
      }
    };
    var PRESET_ORDER=['full','stock_reader','tech_numbers','fundamental','exec_minimal'];
    var toastTimer=null;
    var draggingId=null;

    function cloneLayout(l){
      return JSON.parse(JSON.stringify(l||DEFAULT_LAYOUT));
    }
    function normalizeLayout(raw){
      if(!raw||typeof raw!=='object'||!Array.isArray(raw.left)||!Array.isArray(raw.right))return cloneLayout(DEFAULT_LAYOUT);
      var seen=new Set();
      function cleanCol(col){
        var out=[];
        col.forEach(function(slot){
          var arr=Array.isArray(slot)?slot:[slot];
          var row=[];
          arr.forEach(function(id){
            if(typeof id==='string'&&ALL_WIDGET_IDS.indexOf(id)!==-1&&!seen.has(id)){
              seen.add(id);
              row.push(id);
            }
          });
          if(row.length)out.push(row.slice(0,2));
        });
        return out;
      }
      var res={left:cleanCol(raw.left),right:cleanCol(raw.right)};
      ALL_WIDGET_IDS.forEach(function(id){
        if(!seen.has(id)){
          (RIGHT_DEFAULT_SET[id]?res.right:res.left).push([id]);
          seen.add(id);
        }
      });
      return res;
    }
    function readLocalHidden(){
      try{
        var v=JSON.parse(localStorage.getItem(KEY)||'[]');
        return Array.isArray(v)?v:[];
      }catch(e){ return []; }
    }
    function readLocalLayout(){
      try{
        var raw=localStorage.getItem(LAYOUT_KEY);
        return raw?normalizeLayout(JSON.parse(raw)):cloneLayout(DEFAULT_LAYOUT);
      }catch(e){ return cloneLayout(DEFAULT_LAYOUT); }
    }
    var hidden=new Set(readLocalHidden());
    var layout=readLocalLayout();
    var activePreset=localStorage.getItem(PRESET_KEY)||'';

    function persist(includeLayout){
      var arr=Array.from(hidden);
      try{ localStorage.setItem(KEY,JSON.stringify(arr)); }catch(e){}
      try{ localStorage.setItem(PRESET_KEY,activePreset||''); }catch(e){}
      var payload={hidden:arr};
      if(includeLayout){
        try{ localStorage.setItem(LAYOUT_KEY,JSON.stringify(layout)); }catch(e){}
        payload.layout=layout;
      }
      return window.IDX_fetch('/api/prefs/widgets',{
        method:'POST',
        headers:{'Content-Type':'application/json'},
        body:JSON.stringify(payload)
      }).catch(function(){});
    }

    function ensurePanelControls(panel){
      if(panel.dataset.wsBound==='1')return;
      panel.dataset.wsBound='1';
      var id=panel.dataset.widget;
      var head=panel.querySelector('.panel-head')||panel.querySelector('.chart-topbar');
      if(head){
        var grip=document.createElement('span');
        grip.className='widget-drag-handle';
        grip.title='Drag to move or swap with another box';
        grip.setAttribute('aria-label','Drag to reorder');
        grip.innerHTML='<svg width="12" height="14" viewBox="0 0 12 14" fill="currentColor" aria-hidden="true"><circle cx="3.5" cy="3" r="1.25"/><circle cx="8.5" cy="3" r="1.25"/><circle cx="3.5" cy="7" r="1.25"/><circle cx="8.5" cy="7" r="1.25"/><circle cx="3.5" cy="11" r="1.25"/><circle cx="8.5" cy="11" r="1.25"/></svg>';
        grip.addEventListener('mousedown',function(){ panel.dataset.gripDown='1'; });
        var titleAnchor=head.querySelector('.panel-head-left')||head.querySelector('.panel-title')||head.querySelector('.asset-badge');
        if(titleAnchor){
          titleAnchor.insertBefore(grip,titleAnchor.firstChild);
        } else {
          head.insertBefore(grip,head.firstChild);
        }

        var hideBtn=head.querySelector('.widget-hide-btn');
        if(hideBtn&&hideBtn.parentElement){
          var swapBtn=document.createElement('button');
          swapBtn.type='button';
          swapBtn.className='widget-swap-btn';
          swapBtn.title='Swap Left ↔ Right in this row';
          swapBtn.setAttribute('aria-label','Swap position');
          swapBtn.innerHTML='&#8644;';
          swapBtn.addEventListener('click',function(ev){
            ev.preventDefault();
            ev.stopPropagation();
            swapWithPairSibling(id);
          });
          hideBtn.parentElement.insertBefore(swapBtn,hideBtn);
        }
      }
      panel.setAttribute('draggable','true');
      panel.addEventListener('dragstart',function(e){
        var allow=panel.dataset.gripDown==='1'||document.body.classList.contains('is-editing-layout');
        if(!allow){
          var t=e.target;
          if(t&&t.closest&&t.closest('a,button,input,textarea,select,svg,table')){ e.preventDefault(); return; }
          if(!(t&&t.closest&&t.closest('.panel-head,.chart-topbar'))){ e.preventDefault(); return; }
        }
        panel.dataset.gripDown='0';
        draggingId=id;
        panel.classList.add('is-dragging');
        document.body.classList.add('is-dragging-any');
        if(e.dataTransfer){
          e.dataTransfer.effectAllowed='move';
          e.dataTransfer.setData('text/plain',id);
        }
      });
      panel.addEventListener('dragend',function(){
        panel.dataset.gripDown='0';
        draggingId=null;
        panel.classList.remove('is-dragging');
        document.body.classList.remove('is-dragging-any');
        document.querySelectorAll('.is-drop-target').forEach(function(x){ x.classList.remove('is-drop-target'); });
      });
      panel.addEventListener('dragover',function(e){
        if(!draggingId||draggingId===id)return;
        e.preventDefault();
        if(e.dataTransfer)e.dataTransfer.dropEffect='move';
        panel.classList.add('is-drop-target');
      });
      panel.addEventListener('dragleave',function(e){
        if(!panel.contains(e.relatedTarget))panel.classList.remove('is-drop-target');
      });
      panel.addEventListener('drop',function(e){
        e.preventDefault();
        panel.classList.remove('is-drop-target');
        var src=draggingId||(e.dataTransfer&&e.dataTransfer.getData('text/plain'));
        if(!src||src===id)return;
        swapWidgets(src,id);
      });
    }

    function flashWidget(id){
      var el=document.querySelector('[data-widget="'+id+'"]');
      if(!el)return;
      el.classList.remove('is-just-swapped');
      void el.offsetWidth;
      el.classList.add('is-just-swapped');
    }

    function swapWidgets(idA,idB){
      var posA=null,posB=null;
      ['left','right'].forEach(function(col){
        layout[col].forEach(function(row,ri){
          row.forEach(function(w,ci){
            if(w===idA)posA={col:col,ri:ri,ci:ci};
            if(w===idB)posB={col:col,ri:ri,ci:ci};
          });
        });
      });
      if(!posA||!posB)return;
      layout[posA.col][posA.ri][posA.ci]=idB;
      layout[posB.col][posB.ri][posB.ci]=idA;
      activePreset='';
      applyDomOrder();
      applyVisibility();
      persist(true);
      flashWidget(idA);
      flashWidget(idB);
    }

    function swapWithPairSibling(id){
      var sibling=null;
      ['left','right'].forEach(function(col){
        layout[col].forEach(function(row){
          if(row.length===2){
            if(row[0]===id)sibling=row[1];
            else if(row[1]===id)sibling=row[0];
          }
        });
      });
      if(sibling)swapWidgets(id,sibling);
    }

    function moveWidgetToCol(id,targetCol){
      ['left','right'].forEach(function(col){
        layout[col]=layout[col].map(function(row){
          return row.filter(function(w){ return w!==id; });
        }).filter(function(row){ return row.length>0; });
      });
      layout[targetCol].push([id]);
      activePreset='';
      applyDomOrder();
      applyVisibility();
      persist(true);
      flashWidget(id);
    }

    function applyDomOrder(){
      var grid=document.getElementById('wsGrid');
      if(!grid)return;
      var leftCol=grid.querySelector('[data-ws-col="left"]');
      var rightCol=grid.querySelector('[data-ws-col="right"]');
      if(!leftCol||!rightCol)return;
      var byId={};
      grid.querySelectorAll('[data-widget]').forEach(function(el){
        ensurePanelControls(el);
        byId[el.dataset.widget]=el;
      });
      function rebuildCol(colEl,rows,colKey){
        var dz=colEl.querySelector('.ws-col-dropzone');
        while(colEl.firstChild)colEl.removeChild(colEl.firstChild);
        rows.forEach(function(row){
          var els=row.map(function(id){ return byId[id]; }).filter(Boolean);
          if(!els.length)return;
          if(els.length===2){
            var split=document.createElement('div');
            split.className='bento-split';
            els.forEach(function(el){
              var sb=el.querySelector('.widget-swap-btn');
              if(sb)sb.style.display='';
              split.appendChild(el);
            });
            colEl.appendChild(split);
          } else {
            var sb=els[0].querySelector('.widget-swap-btn');
            if(sb)sb.style.display='none';
            colEl.appendChild(els[0]);
          }
        });
        if(!dz){
          dz=document.createElement('div');
          dz.className='ws-col-dropzone';
          dz.dataset.dropCol=colKey;
          dz.textContent='Drop any box here to move to '+(colKey==='left'?'Left':'Right')+' column';
          dz.addEventListener('dragover',function(e){
            if(!draggingId)return;
            e.preventDefault();
            dz.classList.add('is-drop-target');
          });
          dz.addEventListener('dragleave',function(){ dz.classList.remove('is-drop-target'); });
          dz.addEventListener('drop',function(e){
            e.preventDefault();
            dz.classList.remove('is-drop-target');
            var src=draggingId||(e.dataTransfer&&e.dataTransfer.getData('text/plain'));
            if(src)moveWidgetToCol(src,colKey);
          });
        }
        colEl.appendChild(dz);
      }
      rebuildCol(leftCol,layout.left,'left');
      rebuildCol(rightCol,layout.right,'right');
    }

    function showToastMsg(html){
      var toast=document.getElementById('undoToast');
      if(!toast)return;
      toast.innerHTML=html;
      toast.classList.add('is-open');
      clearTimeout(toastTimer);
      toastTimer=setTimeout(function(){ toast.classList.remove('is-open'); },4200);
    }

    function syncWorkspaceToolbar(){
      var countEl=document.getElementById('wsHiddenCount');
      if(countEl){
        var n=hidden.size;
        countEl.textContent=n>0?(n+' hidden'):'All visible';
        countEl.style.display=n>0?'':'none';
      }
      var pList=document.getElementById('wsPresetList');
      if(pList){
        var ph='';
        PRESET_ORDER.forEach(function(k){
          var p=PRESETS[k];
          if(!p)return;
          var visCnt=ALL_WIDGET_IDS.length-p.hidden.length;
          var isAct=activePreset===k?' is-active':'';
          ph+='<button type="button" class="ws-preset-item'+isAct+'" data-apply-preset="'+k+'">'
            +'<span class="ws-preset-top"><strong>'+p.name+'</strong><span class="badge">'+visCnt+' boxes</span></span>'
            +'<span class="ws-preset-desc">'+p.desc+'</span>'
            +'</button>';
        });
        pList.innerHTML=ph;
        pList.querySelectorAll('[data-apply-preset]').forEach(function(b){
          b.addEventListener('click',function(){
            var pk=b.dataset.applyPreset;
            window.IDXWidgets.applyPreset(pk);
            var pm=document.getElementById('wsPresetMenu');
            if(pm)pm.classList.remove('is-open');
          });
        });
      }
      var menu=document.getElementById('wsAddMenu');
      if(menu){
        var list=menu.querySelector('#wsAddList');
        if(list){
          var grid=document.getElementById('wsGrid');
          if(!grid)return;
          var html='';
          ALL_WIDGET_IDS.forEach(function(id){
            var el=grid.querySelector('[data-widget="'+id+'"]');
            if(!el)return;
            var lbl=el.dataset.widgetLabel||id;
            var on=!hidden.has(id);
            html+='<label class="ws-add-item"><span>'+String(lbl).replace(/</g,'&lt;')+'</span><input type="checkbox" data-ws-toggle="'+id+'"'+(on?' checked':'')+'></label>';
          });
          list.innerHTML=html;
          list.querySelectorAll('[data-ws-toggle]').forEach(function(cb){
            cb.addEventListener('change',function(){
              if(cb.checked)window.IDXWidgets.show(cb.dataset.wsToggle);
              else window.IDXWidgets.hide(cb.dataset.wsToggle);
            });
          });
        }
      }
    }

    function applyVisibility(){
      document.querySelectorAll('[data-widget]').forEach(function(el){
        el.classList.toggle('is-widget-hidden',hidden.has(el.dataset.widget));
      });
      document.querySelectorAll('.bento-split').forEach(function(sp){
        var kids=Array.prototype.slice.call(sp.children).filter(function(c){ return c.hasAttribute('data-widget'); });
        if(!kids.length)return;
        var vis=kids.filter(function(c){ return !c.classList.contains('is-widget-hidden'); }).length;
        sp.classList.toggle('is-widget-hidden',vis===0);
        sp.classList.toggle('is-single',vis===1);
        kids.forEach(function(k){
          var sb=k.querySelector('.widget-swap-btn');
          if(sb)sb.style.display=(vis===2)?'':'none';
        });
      });
      document.querySelectorAll('.bento-grid').forEach(function(grid){
        var cols=Array.prototype.slice.call(grid.children).filter(function(c){ return c.classList.contains('col-stack'); });
        if(cols.length!==2)return;
        var visibleCols=0;
        cols.forEach(function(col){
          var panels=Array.prototype.slice.call(col.querySelectorAll('[data-widget]'));
          if(!panels.length){ visibleCols++; return; }
          var hasVis=panels.some(function(p){ return !p.classList.contains('is-widget-hidden'); });
          col.classList.toggle('is-widget-hidden',!hasVis&&!document.body.classList.contains('is-editing-layout'));
          if(hasVis||document.body.classList.contains('is-editing-layout'))visibleCols++;
        });
        grid.classList.toggle('is-single-col',visibleCols<=1);
      });
      syncWorkspaceToolbar();
    }

    function showUndoToast(id,label){
      showToastMsg('<span>Hid <strong>'+String(label||id).replace(/</g,'&lt;')+'</strong></span>'
        +'<button type="button" class="btn btn-sm btn-primary" id="toastUndoBtn">Undo</button>'
        +'<a class="btn btn-sm" href="/settings?lang='+encodeURIComponent(document.documentElement.dataset.lang||'en')+'#customize-workspace">Settings</a>');
      var ub=document.getElementById('toastUndoBtn');
      if(ub)ub.addEventListener('click',function(){
        window.IDXWidgets.show(id);
        var toast=document.getElementById('undoToast');
        if(toast)toast.classList.remove('is-open');
      });
    }

    window.IDXWidgets={
      getHidden:function(){ return Array.from(hidden); },
      isHidden:function(id){ return hidden.has(id); },
      getLayout:function(){ return cloneLayout(layout); },
      getPresets:function(){ return PRESETS; },
      getAllIds:function(){ return ALL_WIDGET_IDS.slice(); },
      swap:swapWidgets,
      applyPreset:function(key){
        var p=PRESETS[key];
        if(!p)return;
        hidden=new Set(p.hidden||[]);
        layout=normalizeLayout(cloneLayout(p.layout||DEFAULT_LAYOUT));
        activePreset=key;
        applyDomOrder();
        applyVisibility();
        var pr=persist(true);
        showToastMsg('<span>Applied preset <strong>'+p.name+'</strong></span><button type="button" class="btn btn-sm" id="toastPresetReset">Reset</button>');
        var rb=document.getElementById('toastPresetReset');
        if(rb)rb.addEventListener('click',function(){ window.IDXWidgets.resetAll(); });
        window.dispatchEvent(new CustomEvent('idx-widgets-synced',{detail:Array.from(hidden)}));
        return pr;
      },
      hide:function(id,label){
        hidden.add(id);
        activePreset='';
        applyVisibility();
        persist(false);
        if(label)showUndoToast(id,label);
      },
      show:function(id){
        hidden.delete(id);
        activePreset='';
        applyVisibility();
        persist(false);
      },
      setHidden:function(list){
        hidden=new Set(Array.isArray(list)?list:[]);
        activePreset='';
        applyVisibility();
        return persist(false);
      },
      resetAll:function(){
        hidden=new Set();
        layout=cloneLayout(DEFAULT_LAYOUT);
        activePreset='full';
        applyDomOrder();
        applyVisibility();
        return persist(true);
      },
      apply:function(){ applyDomOrder(); applyVisibility(); }
    };

    document.addEventListener('click',function(e){
      var btn=e.target&&e.target.closest?e.target.closest('.widget-hide-btn'):null;
      if(btn){
        var panel=btn.closest('[data-widget]');
        if(panel)window.IDXWidgets.hide(panel.dataset.widget,panel.dataset.widgetLabel||panel.dataset.widget);
        return;
      }
      var editBtn=e.target&&e.target.closest?e.target.closest('#wsEditToggleBtn'):null;
      if(editBtn){
        var on=document.body.classList.toggle('is-editing-layout');
        editBtn.textContent=on?'Done':'Customize Layout';
        editBtn.classList.toggle('btn-primary',on);
        applyVisibility();
        return;
      }
      var presetBtn=e.target&&e.target.closest?e.target.closest('#wsPresetBtn'):null;
      if(presetBtn){
        var pm=document.getElementById('wsPresetMenu');
        var am=document.getElementById('wsAddMenu');
        if(am)am.classList.remove('is-open');
        if(pm){ syncWorkspaceToolbar(); pm.classList.toggle('is-open'); }
        return;
      }
      var addBtn=e.target&&e.target.closest?e.target.closest('#wsAddBoxBtn'):null;
      if(addBtn){
        var menu=document.getElementById('wsAddMenu');
        var pm2=document.getElementById('wsPresetMenu');
        if(pm2)pm2.classList.remove('is-open');
        if(menu){
          syncWorkspaceToolbar();
          menu.classList.toggle('is-open');
        }
        return;
      }
      var resetBtn=e.target&&e.target.closest?e.target.closest('#wsResetLayoutBtn'):null;
      if(resetBtn){
        window.IDXWidgets.resetAll();
        return;
      }
      var addWrap=e.target&&e.target.closest?e.target.closest('.ws-add-wrap'):null;
      if(!addWrap){
        var m1=document.getElementById('wsAddMenu');
        var m2=document.getElementById('wsPresetMenu');
        if(m1)m1.classList.remove('is-open');
        if(m2)m2.classList.remove('is-open');
      }
    });

    applyDomOrder();
    applyVisibility();
    fetch('/api/prefs/widgets').then(function(r){ return r.json(); }).then(function(d){
      if(!d)return;
      if(Array.isArray(d.hidden)){
        hidden=new Set(d.hidden);
        try{ localStorage.setItem(KEY,JSON.stringify(d.hidden)); }catch(e){}
      }
      if(d.layout&&typeof d.layout==='object'){
        layout=normalizeLayout(d.layout);
        try{ localStorage.setItem(LAYOUT_KEY,JSON.stringify(layout)); }catch(e){}
      }
      applyDomOrder();
      applyVisibility();
      window.dispatchEvent(new CustomEvent('idx-widgets-synced',{detail:Array.from(hidden)}));
    }).catch(function(){});
  })();
  }

  // ---------- Live Streaming SSE Filing Q&A (Pre-Analyzed Brief + FTS5) ----------
  function bindQa(){
  (function(){
    var panel=document.getElementById('ai-assistant');
    var form=document.getElementById('qaAjaxForm');
    var inp=document.getElementById('qaInput');
    var feed=document.getElementById('qa-feed');
    var sendBtn=document.getElementById('qaSendBtn');
    var stopBtn=document.getElementById('qaStopBtn');
    var briefPill=document.getElementById('qaBriefPill');
    if(!panel||!form||!inp||!feed)return;
    var ticker=panel.dataset.qaTicker||'';
    var market=panel.dataset.qaMarket||'IDX';
    var busy=false;
    var activeCtrl=null;

    function escH(s){ return String(s||'').replace(/&/g,'&amp;').replace(/</g,'&lt;').replace(/>/g,'&gt;').replace(/"/g,'&quot;'); }
    function inlineMd(line){
      var s=escH(line);
      s=s.replace(/\*\*([^*]+)\*\*/g,'<strong>$1</strong>');
      s=s.replace(/__([^_]+)__/g,'<strong>$1</strong>');
      s=s.replace(/`([^`]+)`/g,'<code>$1</code>');
      s=s.replace(/\*([^\s*][^*]*)\*/g,'<em>$1</em>');
      s=s.replace(/\[((?:Annual|ESG|Financials?|Statements|MD&amp;A|Risk Factors|p\.\d+)[^\]]{0,24})\]/gi,'<span class="qa-cite">[$1]</span>');
      return s;
    }
    function renderMdLive(raw, streaming){
      var lines=String(raw||'').split(/\r?\n/);
      var html='', inList=false;
      for(var i=0;i<lines.length;i++){
        var ln=lines[i].trim();
        if(!ln){ if(inList){ html+='</ul>'; inList=false; } continue; }
        var m=ln.match(/^[-*•]\s+(.*)$/);
        if(m){
          if(!inList){ html+='<ul>'; inList=true; }
          html+='<li>'+inlineMd(m[1])+'</li>';
        }else{
          if(inList){ html+='</ul>'; inList=false; }
          html+='<p>'+inlineMd(ln)+'</p>';
        }
      }
      if(inList) html+='</ul>';
      if(streaming){
        if(!html) html='<p><span class="qa-stream-cursor"></span></p>';
        else if(html.endsWith('</p>')) html=html.slice(0,-4)+'<span class="qa-stream-cursor"></span></p>';
        else if(html.endsWith('</li></ul>')) html=html.slice(0,-10)+'<span class="qa-stream-cursor"></span></li></ul>';
        else html+='<span class="qa-stream-cursor"></span>';
      }
      return html;
    }
    function setStreamingUi(on){
      busy=on;
      if(stopBtn) stopBtn.classList.toggle('is-active', on);
      if(sendBtn) sendBtn.style.display=on?'none':'';
    }
    if(stopBtn){
      stopBtn.addEventListener('click',function(){
        if(activeCtrl){ try{ activeCtrl.abort(); }catch(e){} }
      });
    }
    function scrollNearBottom(){
      if(feed.scrollHeight - feed.scrollTop - feed.clientHeight < 140){
        feed.scrollTop=feed.scrollHeight;
      }
    }
    function askAjax(q){
      q=String(q||'').trim();
      if(!q||busy)return;
      setStreamingUi(true);
      var uDiv=document.createElement('div');
      uDiv.className='qa-msg qa-msg-user';
      uDiv.innerHTML=escH(q)+'<span class="qa-meta">You</span>';
      feed.appendChild(uDiv);
      var bDiv=document.createElement('div');
      bDiv.className='qa-msg qa-msg-bot is-streaming';
      var bodyEl=document.createElement('div');
      bodyEl.className='qa-body';
      bodyEl.innerHTML='<p>Searching pre-analyzed brief &amp; filings<span class="qa-stream-cursor"></span></p>';
      var metaEl=document.createElement('span');
      metaEl.className='qa-meta';
      metaEl.textContent='Streaming…';
      bDiv.appendChild(bodyEl);
      bDiv.appendChild(metaEl);
      feed.appendChild(bDiv);
      feed.scrollTop=feed.scrollHeight;
      inp.value='';

      var acc='';
      var finalMode='Grounded';
      var gotDone=false;
      var ctrl=(typeof AbortController!=='undefined')?new AbortController():null;
      activeCtrl=ctrl;

      window.IDX_fetch('/api/qa/stream',{
        method:'POST',
        headers:{'Content-Type':'application/json','Accept':'text/event-stream'},
        body:JSON.stringify({ticker:ticker,market:market,question:q}),
        signal:ctrl?ctrl.signal:undefined
      }).then(function(resp){
        if(!resp.ok||!resp.body||!resp.body.getReader){
          throw new Error('stream_unavailable');
        }
        var reader=resp.body.getReader();
        var dec=new TextDecoder('utf-8');
        var buf='';
        var curEvent='message';
        function pump(){
          return reader.read().then(function(res){
            if(res.done){
              if(!gotDone){
                bDiv.classList.remove('is-streaming');
                bodyEl.innerHTML=renderMdLive(acc||'No response.', false);
                metaEl.textContent=finalMode;
              }
              return;
            }
            buf+=dec.decode(res.value,{stream:true});
            var parts=buf.split('\n');
            buf=parts.pop();
            for(var i=0;i<parts.length;i++){
              var ln=parts[i].replace(/\r$/,'');
              if(ln===''){ curEvent='message'; continue; }
              if(ln.indexOf('event:')===0){ curEvent=ln.slice(6).trim(); continue; }
              if(ln.indexOf('data:')===0){
                var rawD=ln.slice(5).trim();
                if(!rawD)continue;
                var obj=null;
                try{ obj=JSON.parse(rawD); }catch(e){ continue; }
                if(curEvent==='meta'){
                  finalMode=obj.mode||finalMode;
                  metaEl.textContent=finalMode+' · streaming…';
                  if(briefPill&&obj.brief_label) briefPill.textContent=obj.brief_label;
                }else if(curEvent==='delta'){
                  acc+=(obj.text||'');
                  bodyEl.innerHTML=renderMdLive(acc, true);
                  scrollNearBottom();
                }else if(curEvent==='done'){
                  gotDone=true;
                  bDiv.classList.remove('is-streaming');
                  bodyEl.innerHTML=obj.answer_html||renderMdLive(acc, false);
                  metaEl.textContent=obj.mode||finalMode;
                  scrollNearBottom();
                }else if(curEvent==='error'){
                  gotDone=true;
                  bDiv.classList.remove('is-streaming');
                  bodyEl.innerHTML='<p>'+escH(obj.message||'Error generating response.')+'</p>';
                  metaEl.textContent='Error';
                }
              }
            }
            return pump();
          });
        }
        return pump();
      }).catch(function(err){
        bDiv.classList.remove('is-streaming');
        if(err&&err.name==='AbortError'){
          bodyEl.innerHTML=renderMdLive(acc||'_Stopped._', false);
          metaEl.textContent=finalMode+' · stopped';
          return;
        }
        // Fallback to non-streaming /api/qa if streaming was blocked
        return window.IDX_fetch('/api/qa',{
          method:'POST',
          headers:{'Content-Type':'application/json'},
          body:JSON.stringify({ticker:ticker,market:market,question:q})
        }).then(function(r){ return r.json(); }).then(function(d){
          if(d&&d.ok){
            bodyEl.innerHTML=d.answer_html||'<p>No response.</p>';
            metaEl.textContent=d.mode||'Grounded';
          }else{
            bodyEl.innerHTML='<p>Could not answer right now. Try again.</p>';
            metaEl.textContent='Error';
          }
          feed.scrollTop=feed.scrollHeight;
        }).catch(function(){
          bodyEl.innerHTML='<p>Connection interrupted. Please retry.</p>';
          metaEl.textContent='Offline';
        });
      }).finally(function(){
        activeCtrl=null;
        setStreamingUi(false);
        inp.focus();
      });
    }
    form.addEventListener('submit',function(e){
      e.preventDefault();
      askAjax(inp.value);
    });
    panel.querySelectorAll('.qa-chip-ajax').forEach(function(chip){
      chip.addEventListener('click',function(e){
        if(e.ctrlKey||e.metaKey||e.shiftKey)return;
        e.preventDefault();
        askAjax(chip.dataset.qaQ||chip.textContent);
      });
    });
  })();
  }

  // ---------- Live Interactive Valuation / DCF Sandbox ----------
  function bindDcf(){
  (function(){
    var box=document.getElementById('dcfSandbox');
    if(!box||!box.dataset.dcf)return;
    var cfg;
    try{ cfg=JSON.parse(box.dataset.dcf); }catch(e){ return; }
    var s1=document.getElementById('dcfS1'), s2=document.getElementById('dcfS2'),
        s3=document.getElementById('dcfS3'), s4=document.getElementById('dcfS4');
    var v1=document.getElementById('dcfV1'), v2=document.getElementById('dcfV2'),
        v3=document.getElementById('dcfV3'), v4=document.getElementById('dcfV4');
    var fvEl=document.getElementById('dcfFv'), upEl=document.getElementById('dcfUp'),
        mosEl=document.getElementById('dcfMos'), verdEl=document.getElementById('dcfVerd'),
        subEl=document.getElementById('dcfSub'), xlBtn=document.getElementById('dcfExportBtn');
    if(!s1||!s2||!s3||!s4)return;
    var isIdr=(cfg.currency||'').toUpperCase()==='IDR';
    function fmtP(x){
      if(!isFinite(x))return 'n/a';
      return x.toLocaleString('en-US',{minimumFractionDigits:isIdr?0:2,maximumFractionDigits:isIdr?0:2});
    }
    function fmtBig(x){
      if(!isFinite(x))return 'n/a';
      var a=Math.abs(x), sign=x<0?'-':'';
      if(a>=1e12)return sign+(a/1e12).toFixed(2)+'T';
      if(a>=1e9)return sign+(a/1e9).toFixed(2)+'B';
      if(a>=1e6)return sign+(a/1e6).toFixed(1)+'M';
      return sign+a.toFixed(0);
    }
    function recalc(){
      var p1=parseFloat(s1.value), p2=parseFloat(s2.value), p3=parseFloat(s3.value), p4=parseFloat(s4.value);
      if(v1)v1.textContent=p1.toFixed(1)+'%';
      if(v2)v2.textContent=p2.toFixed(1)+'%';
      if(v3)v3.textContent=p3.toFixed(1)+'%';
      if(v4)v4.textContent=(cfg.is_bank?(p4>=0?'+':'')+p4.toFixed(0)+'%':p4.toFixed(1)+'%');

      var fv=NaN, subTxt='';
      if(cfg.is_bank){
        var roe=p1/100, coe=p2/100, g=Math.min(p3/100, coe-0.01);
        var bvps=cfg.bvps*(1+p4/100);
        var jpbv=Math.max(0.2,Math.min(6.0,(roe-g)/Math.max(0.01,coe-g)));
        fv=bvps*jpbv;
        subTxt='Justified P/B: <strong>'+jpbv.toFixed(2)+'x</strong> · Adj. BVPS: <strong>'+cfg.currency+' '+fmtP(bvps)+'</strong>';
      } else {
        var gr=p1/100, em=p2/100, wacc=p3/100, tg=Math.min(p4/100, wacc-0.01);
        var rev=cfg.rev, wcPrev=(cfg.wc_days/365)*rev, pvSum=0, lastFcff=0;
        for(var i=1;i<=5;i++){
          rev*=(1+gr);
          var ebitda=rev*em;
          var da=rev*cfg.da_pct;
          var nopat=(ebitda-da)*(1-cfg.tax);
          var capex=rev*cfg.capex_pct;
          var wcNow=(cfg.wc_days/365)*rev;
          var fcff=nopat+da-capex-(wcNow-wcPrev);
          wcPrev=wcNow;
          pvSum+=fcff/Math.pow(1+wacc,i);
          lastFcff=fcff;
        }
        var term=(wacc>tg)?(lastFcff*(1+tg)/(wacc-tg)):(lastFcff*10);
        var ev=pvSum+term/Math.pow(1+wacc,5);
        var eq=ev-cfg.net_debt;
        fv=cfg.shares>0?(eq/cfg.shares):NaN;
        subTxt='Implied EV: <strong>'+cfg.currency+' '+fmtBig(ev)+'</strong> · Equity Value: <strong>'+cfg.currency+' '+fmtBig(eq)+'</strong>';
      }
      var cp=cfg.price;
      var mos=fv*(cfg.is_bank?0.80:0.75);
      if(fvEl)fvEl.textContent=isFinite(fv)?(cfg.currency+' '+fmtP(fv)):'n/a';
      if(mosEl)mosEl.textContent=isFinite(mos)?(cfg.currency+' '+fmtP(mos)):'n/a';
      if(subEl)subEl.innerHTML=subTxt;
      if(cp>0&&isFinite(fv)){
        var up=(fv/cp-1)*100;
        if(upEl){
          upEl.textContent=(up>=0?'+':'')+up.toFixed(1)+'%';
          upEl.className='dcf-kpi-v '+(up>=5?'up':(up<=-5?'down':'flat'));
        }
        var vTxt='HOLD', vCls='badge';
        if(up>=20){ vTxt='BUY · Undervalued'; vCls='badge green'; }
        else if(up<=-15){ vTxt='SELL · Overvalued'; vCls='badge red'; }
        else { vTxt='HOLD · Fairly Valued'; vCls='badge amber'; }
        if(verdEl){ verdEl.textContent=vTxt; verdEl.className=vCls; }
      }
      if(xlBtn){
        var qs='?market='+encodeURIComponent(cfg.market);
        if(!cfg.is_bank){
          qs+='&growth='+(p1/100).toFixed(4)+'&wacc='+(p3/100).toFixed(4)+'&terminal='+(p4/100).toFixed(4);
        } else {
          qs+='&terminal='+(p3/100).toFixed(4);
        }
        xlBtn.href=withToken('/model/'+encodeURIComponent(cfg.ticker)+qs);
      }
    }
    [s1,s2,s3,s4].forEach(function(sl){ sl.addEventListener('input',recalc); });
    box.querySelectorAll('[data-dcf-case]').forEach(function(btn){
      btn.addEventListener('click',function(){
        var c=btn.dataset.dcfCase;
        box.querySelectorAll('[data-dcf-case]').forEach(function(b){ b.classList.toggle('active',b===btn); });
        if(cfg.is_bank){
          if(c==='bear'){ s1.value=Math.max(5,cfg.s1-3).toFixed(1); s2.value=Math.min(18,cfg.s2+1.2).toFixed(1); s3.value=Math.max(1,cfg.s3-0.5).toFixed(1); s4.value='-5'; }
          else if(c==='bull'){ s1.value=Math.min(30,cfg.s1+2).toFixed(1); s2.value=Math.max(7,cfg.s2-0.8).toFixed(1); s3.value=Math.min(6,cfg.s3+0.5).toFixed(1); s4.value='5'; }
          else { s1.value=cfg.s1.toFixed(1); s2.value=cfg.s2.toFixed(1); s3.value=cfg.s3.toFixed(1); s4.value='0'; }
        } else {
          if(c==='bear'){ s1.value=Math.max(-5,cfg.s1-4).toFixed(1); s2.value=Math.max(5,cfg.s2-1.5).toFixed(1); s3.value=Math.min(18,cfg.s3+1).toFixed(1); s4.value=Math.max(1,cfg.s4-0.5).toFixed(1); }
          else if(c==='bull'){ s1.value=Math.min(35,cfg.s1+3).toFixed(1); s2.value=Math.min(75,cfg.s2+1.5).toFixed(1); s3.value=Math.max(5,cfg.s3-1).toFixed(1); s4.value=Math.min(6,cfg.s4+0.5).toFixed(1); }
          else { s1.value=cfg.s1.toFixed(1); s2.value=cfg.s2.toFixed(1); s3.value=cfg.s3.toFixed(1); s4.value=cfg.s4.toFixed(1); }
        }
        recalc();
      });
    });
    recalc();
  })();
  }

  // ---------- Personal Thesis Notes & Target Buy Price (SQLite-Persisted) ----------
  function bindThesisNotes(){
  (function(){
    var form=document.getElementById('thesisNotesForm');
    if(!form)return;
    var ticker=form.dataset.ticker||'', market=form.dataset.market||'IDX';
    var price=parseFloat(form.dataset.price||'0')||0;
    var tgtInp=document.getElementById('noteTargetInput');
    var txtInp=document.getElementById('noteThesisInput');
    var distEl=document.getElementById('noteTargetDist');
    var stEl=document.getElementById('noteSaveStatus');
    function updateDist(){
      if(!distEl||!tgtInp)return;
      var t=parseFloat(tgtInp.value);
      if(!isFinite(t)||t<=0||price<=0){ distEl.textContent='No target set'; distEl.className='badge'; return; }
      var diff=(t/price-1)*100;
      if(price<=t){ distEl.textContent='In buy zone ('+(diff>=0?'+':'')+diff.toFixed(1)+'%)'; distEl.className='badge green'; }
      else { distEl.textContent=diff.toFixed(1)+'% to target'; distEl.className='badge amber'; }
    }
    if(tgtInp)tgtInp.addEventListener('input',updateDist);
    updateDist();
    form.addEventListener('submit',function(e){
      e.preventDefault();
      var tVal=parseFloat(tgtInp&&tgtInp.value);
      var payload={ market:market, target_buy:(isFinite(tVal)&&tVal>0)?tVal:null, thesis:txtInp?txtInp.value:'' };
      if(stEl)stEl.textContent='Saving…';
      window.IDX_fetch('/api/notes/'+encodeURIComponent(ticker),{
        method:'POST',
        headers:{'Content-Type':'application/json'},
        body:JSON.stringify(payload)
      }).then(function(r){ return r.json(); }).then(function(d){
        if(d&&d.ok&&stEl){ stEl.textContent='Saved locally · '+(d.updated_at||'just now'); }
        updateDist();
      }).catch(function(){ if(stEl)stEl.textContent='Save failed'; });
    });
  })();
  }

  // Re-run content binders after a partial navigation swaps #main-content.
  function bindContent(){
    try { bindChartHover(); } catch(e) {}
    try { bindFileSlots(); } catch(e) {}
    try { bindWatchlist(); } catch(e) {}
    try { bindWorkspace(); } catch(e) {}
    try { bindQa(); } catch(e) {}
    try { bindDcf(); } catch(e) {}
    try { bindThesisNotes(); } catch(e) {}
    try { rewriteTokenLinks(document); } catch(e) {}
  }
  bindContent();
  document.addEventListener('idx:navigated',bindContent);

  // Hidden idx_token fields in server-rendered POST forms (upload, auto-download).
  function fillTokens(root){
    var t=csrfToken();
    if(!t)return;
    (root||document).querySelectorAll('form input[name="idx_token"]').forEach(function(inp){ inp.value=t; });
  }
  document.addEventListener('submit',function(e){ fillTokens(e.target); },true);
  fillTokens(document);
  document.addEventListener('idx:navigated',function(){ fillTokens(document); });
  // Partial navigation replaces #main-content; anything bound to the old
  // upload/job panels (banner scroll, job polling) starts again for the new DOM.
  document.addEventListener('idx:navigated',function(){
    try { startJobPolling(); } catch(e) {}
    try { scrollNoticeIntoView(); } catch(e) {}
  });

  // Upload banner: scroll the upload panel into view after a reload.
  function scrollNoticeIntoView(){
    var scrollNotice=document.querySelector('[data-scroll-to]');
    if(!scrollNotice)return;
    setTimeout(function(){
      var el=document.getElementById(scrollNotice.dataset.scrollTo);
      if(el)el.scrollIntoView({block:'start'});
    },120);
  }
  scrollNoticeIntoView();

  // Filing-analysis job panel: poll /job/{id}/status until done, then refresh.
  function startJobPolling(){
    var panel=document.getElementById('jobPanel');
    if(!panel||panel.dataset.idxPolling==='1')return;
    panel.dataset.idxPolling='1';
    var id=panel.dataset.jobId;
    var bar=document.getElementById('jobBar');
    var stage=document.getElementById('jobStage');
    var note=document.getElementById('jobNote');
    document.querySelectorAll('#uploadSubmitBtn,#autoDlBtn').forEach(function(b){ b.disabled=true; });
    panel.scrollIntoView({block:'start'});
    function poll(){
      fetch('/job/'+encodeURIComponent(id)+'/status').then(function(r){
        if(!r.ok)throw new Error('nf');
        return r.json();
      }).then(function(s){
        if(bar)bar.style.width=s.pct+'%';
        document.querySelectorAll('#jobPanel .job-stages li').forEach(function(li){
          var min=+li.dataset.min;
          li.classList.toggle('is-done',!!s.done||s.pct>min);
          li.classList.toggle('is-active',!s.done&&s.pct>=min);
        });
        if(stage)stage.textContent=s.stage||'';
        if(s.done){
          if(s.error){
            if(note)note.textContent='Failed: '+s.error;
            if(bar)bar.classList.add('error');
          }else{
            if(note)note.textContent='Done, refreshing…';
            var p=new URLSearchParams(location.search);
            p.delete('job');
            p.set('saved','1');
            if(s.note)p.set('warn',s.note);
            setTimeout(function(){ location.search=p.toString(); },350);
          }
        }else{
          setTimeout(poll,800);
        }
      }).catch(function(){
        if(note)note.textContent='Status unavailable. Refresh the page in a moment to see loaded filings.';
      });
    }
    poll();
  }
  startJobPolling();
})();
