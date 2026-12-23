(function(){
  var ALL_IDS=(window.IDXWidgets&&window.IDXWidgets.getAllIds)?window.IDXWidgets.getAllIds():['overview','heatmap','capital','fin_flow','rsi','financials','peers','dcf_sandbox','layer2','layer3','exec_summary','watchlist','thesis_notes','layers_donut','ai_assistant','upload','news'];
  function syncCheckboxes(hiddenList){
    var hset=new Set(hiddenList||[]);
    var active=0;
    document.querySelectorAll('.wt-checkbox').forEach(function(cb){
      var on=!hset.has(cb.dataset.wtId);
      cb.checked=on;
      if(on)active++;
      var card=cb.closest('.widget-toggle-card');
      if(card)card.classList.toggle('is-on',on);
    });
    var badge=document.getElementById('wtActiveCount');
    if(badge)badge.textContent=active+'/'+ALL_IDS.length+' active';
  }
  function saveCurrent(msg){
    var hidden=[];
    document.querySelectorAll('.wt-checkbox').forEach(function(cb){
      if(!cb.checked)hidden.push(cb.dataset.wtId);
    });
    syncCheckboxes(hidden);
    if(window.IDXWidgets)window.IDXWidgets.setHidden(hidden);
    var st=document.getElementById('wtSaveStatus');
    if(st)st.textContent=msg||'Saved! Your Workspace layout has been updated.';
  }
  document.querySelectorAll('.wt-checkbox').forEach(function(cb){
    cb.addEventListener('change',function(){ saveCurrent('Saved! Workspace boxes updated.'); });
  });
  document.querySelectorAll('[data-preset]').forEach(function(btn){
    btn.addEventListener('click',function(){
      var key=btn.dataset.preset;
      if(window.IDXWidgets&&window.IDXWidgets.applyPreset){
        window.IDXWidgets.applyPreset(key);
        syncCheckboxes(window.IDXWidgets.getHidden());
      }
      var st=document.getElementById('wtSaveStatus');
      if(st)st.textContent='Applied "'+btn.textContent.trim()+'" role preset (visibility + box order synced).';
    });
  });
  var rb=document.getElementById('wtResetBtn');
  if(rb)rb.addEventListener('click',function(){
    syncCheckboxes([]);
    if(window.IDXWidgets)window.IDXWidgets.resetAll();
    var st=document.getElementById('wtSaveStatus');
    if(st)st.textContent='All workspace boxes and default positions restored.';
  });
  window.addEventListener('idx-widgets-synced',function(e){ syncCheckboxes(e.detail||[]); });
  if(window.IDXWidgets)syncCheckboxes(window.IDXWidgets.getHidden());

  // Appearance controls
  function refreshAppear(){
    var th=document.documentElement.dataset.theme==='light'?'light':'dark';
    var fx=document.documentElement.dataset.fx==='off'?'off':'on';
    var fn=localStorage.getItem('idx-font')||'md';
    var sn=localStorage.getItem('idx-sound')==='off'?'off':'on';
    document.querySelectorAll('[data-set-theme]').forEach(function(b){ b.classList.toggle('active',b.dataset.setTheme===th); });
    document.querySelectorAll('[data-set-fx]').forEach(function(b){ b.classList.toggle('active',b.dataset.setFx===fx); });
    document.querySelectorAll('[data-set-font]').forEach(function(b){ b.classList.toggle('active',b.dataset.setFont===fn); });
    document.querySelectorAll('[data-set-sound]').forEach(function(b){ b.classList.toggle('active',b.dataset.setSound===sn); });
  }
  document.querySelectorAll('[data-set-theme]').forEach(function(b){
    b.addEventListener('click',function(){
      var v=b.dataset.setTheme;
      document.documentElement.dataset.theme=v;
      localStorage.setItem('idx-theme',v);
      refreshAppear();
    });
  });
  document.querySelectorAll('[data-set-fx]').forEach(function(b){
    b.addEventListener('click',function(){
      var want=b.dataset.setFx;
      var cur=document.documentElement.dataset.fx==='off'?'off':'on';
      if(want!==cur){
        var fxBtn=document.getElementById('fxBtn');
        if(fxBtn)fxBtn.click();
        else { document.documentElement.dataset.fx=want; localStorage.setItem('idx-fx',want); }
      }
      refreshAppear();
    });
  });
  document.querySelectorAll('[data-set-font]').forEach(function(b){
    b.addEventListener('click',function(){
      var v=b.dataset.setFont;
      localStorage.setItem('idx-font',v);
      if(v==='lg'||v==='xl')document.documentElement.dataset.font=v;
      else delete document.documentElement.dataset.font;
      refreshAppear();
    });
  });
  document.querySelectorAll('[data-set-sound]').forEach(function(b){
    b.addEventListener('click',function(){
      localStorage.setItem('idx-sound',b.dataset.setSound);
      window.dispatchEvent(new CustomEvent('idx-sound-changed'));
      refreshAppear();
    });
  });
  window.addEventListener('idx-sound-changed',refreshAppear);
  var riBtn=document.getElementById('replayIntroBtn');
  if(riBtn)riBtn.addEventListener('click',function(){
    if(window.IDXReplayIntro)window.IDXReplayIntro();
  });
  refreshAppear();

  // Provider pill switcher
  var hiddenProv=document.getElementById('providerSelect');
  var modelInp=document.getElementById('inpModel');
  var helpLink=document.getElementById('keyHelpLink');
  var helpNone=document.getElementById('keyHelpNone');
  var urls={gemini:'https://aistudio.google.com/apikey',openai:'https://platform.openai.com/api-keys',anthropic:'https://console.anthropic.com/settings/keys',openrouter:'https://openrouter.ai/keys'};
  function updProv(p,defModel){
    if(hiddenProv)hiddenProv.value=p;
    document.querySelectorAll('.provider-pill').forEach(function(b){ b.classList.toggle('is-active',b.dataset.prov===p); });
    if(defModel&&modelInp)modelInp.value=defModel;
    var u=urls[p];
    if(helpLink&&helpNone){
      if(u){ helpLink.href=u; helpLink.style.display=''; helpNone.style.display='none'; }
      else { helpLink.style.display='none'; helpNone.style.display=''; }
    }
  }
  document.querySelectorAll('.provider-pill').forEach(function(b){
    b.addEventListener('click',function(){ updProv(b.dataset.prov,b.dataset.model); });
  });

  // CSRF token for the settings form (hidden field is also rendered
  // server-side; this keeps it in sync if the meta tag is ever rotated).
  function syncToken(){
    var m=document.querySelector('meta[name="idx-token"]');
    var tok=(window.IDX_CSRF_TOKEN)||(m&&m.getAttribute('content'))||'';
    if(!tok)return;
    document.querySelectorAll('form input[name="idx_token"]').forEach(function(inp){ inp.value=tok; });
  }
  document.addEventListener('submit',syncToken,true);
  syncToken();
})();
