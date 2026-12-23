(function(){
  var hiddenInp=document.getElementById('compsTickers');
  var searchInp=document.getElementById('compsSearchInp');
  var menu=document.getElementById('compsAcMenu');
  var chips=document.getElementById('compsChips');
  var mktSel=document.getElementById('compsMarket');
  var form=document.getElementById('compsForm');
  if(hiddenInp&&searchInp&&menu&&chips){
    function getList(){
      var seen={}, out=[];
      (hiddenInp.value||'').split(',').forEach(function(s){
        var t=s.trim().toUpperCase().replace(/[^A-Z0-9._-]/g,'');
        if(t&&!seen[t]&&out.length<12){ seen[t]=1; out.push(t); }
      });
      return out;
    }
    function setList(arr){
      hiddenInp.value=arr.join(',');
      renderChips();
    }
    function renderChips(){
      var list=getList();
      if(!list.length){
        chips.innerHTML='<span class="xs muted">No stocks selected yet — pick a starter pack or search above.</span>';
        return;
      }
      chips.innerHTML=list.map(function(safe){
        return '<span class="comps-chip">'
          +'<img class="co-logo co-logo-xs" src="/api/logo/'+encodeURIComponent(safe)+'" alt="'+safe+'">'
          +'<span>'+safe+'</span>'
          +'<button type="button" class="comps-chip-rm" data-t="'+safe+'" aria-label="Remove '+safe+'">&times;</button>'
        +'</span>';
      }).join('');
      chips.querySelectorAll('.comps-chip-rm').forEach(function(btn){
        btn.addEventListener('click',function(){
          var rm=btn.dataset.t;
          setList(getList().filter(function(x){ return x!==rm; }));
        });
      });
    }
    function addTicker(t,mkt){
      var clean=String(t||'').trim().toUpperCase().replace(/[^A-Z0-9._-]/g,'');
      if(!clean)return;
      var list=getList();
      if(list.indexOf(clean)===-1&&list.length<12){ list.push(clean); }
      if(mktSel&&(mkt==='US'||mkt==='IDX')&&list.length===1){ mktSel.value=mkt; }
      setList(list);
      searchInp.value='';
      searchInp.focus();
    }
    searchInp.addEventListener('keydown',function(e){
      if(e.key==='Enter'&&!menu.classList.contains('is-open')){
        var raw=(searchInp.value||'').trim();
        if(raw){
          e.preventDefault();
          raw.split(',').forEach(function(part){ addTicker(part,''); });
        }
      }
    });
    if(form)form.addEventListener('submit',function(){
      var raw=(searchInp.value||'').trim();
      if(raw){ raw.split(',').forEach(function(part){ addTicker(part,''); }); }
    });
    function initAc(){
      if(!window.bindStockAutocomplete){ setTimeout(initAc,30); return; }
      window.bindStockAutocomplete(searchInp,menu,{
        onSelect:function(it){ addTicker(it.ticker,it.market); }
      });
    }
    renderChips();
    initAc();
  }

  // Click-to-sort Peer Matrix columns
  var tbl=document.getElementById('compsTable');
  var tbody=document.getElementById('compsTbody');
  if(tbl&&tbody){
    var sortCol=-1, sortAsc=true;
    tbl.querySelectorAll('th.sortable').forEach(function(th){
      th.addEventListener('click',function(){
        var col=parseInt(th.dataset.col,10);
        var typ=th.dataset.type||'num';
        if(sortCol===col){ sortAsc=!sortAsc; }
        else { sortCol=col; sortAsc=(col===0||col===2||col===3||col===4); }
        tbl.querySelectorAll('th.sortable').forEach(function(h){
          h.classList.remove('is-sort-asc','is-sort-desc');
        });
        th.classList.add(sortAsc?'is-sort-asc':'is-sort-desc');
        var rows=Array.prototype.slice.call(tbody.querySelectorAll('tr.comps-data-row'));
        rows.sort(function(a,b){
          if(typ==='str'){
            var sa=(a.dataset.ticker||'');
            var sb=(b.dataset.ticker||'');
            return sortAsc?sa.localeCompare(sb):sb.localeCompare(sa);
          }
          var ta=a.children[col]&&a.children[col].dataset.val;
          var tb=b.children[col]&&b.children[col].dataset.val;
          var na=(ta!==undefined&&ta!=='')?parseFloat(ta):NaN;
          var nb=(tb!==undefined&&tb!=='')?parseFloat(tb):NaN;
          if(!isFinite(na)&&!isFinite(nb))return 0;
          if(!isFinite(na))return 1;
          if(!isFinite(nb))return -1;
          return sortAsc?(na-nb):(nb-na);
        });
        rows.forEach(function(r){ tbody.appendChild(r); });
      });
    });
  }

  // Safe CSV Export (neutralizes spreadsheet formula-injection prefixes =, +, -, @)
  var csvBtn=document.getElementById('compsCsvBtn');
  if(csvBtn&&tbl){
    function csvCell(s){
      var t=String(s||'').replace(/\s+/g,' ').trim();
      if(/^[=+\-@\t\r]/.test(t))t="'"+t;
      return '"'+t.replace(/"/g,'""')+'"';
    }
    csvBtn.addEventListener('click',function(){
      var lines=[];
      lines.push(['Ticker','Company','Price','P/E','PBV','EV/EBITDA','Div %','ROE','Net Margin','Rev Growth'].map(csvCell).join(','));
      tbl.querySelectorAll('tbody tr.comps-data-row').forEach(function(tr){
        var cells=tr.querySelectorAll('td');
        var vals=[tr.dataset.ticker||'', tr.dataset.name||''];
        for(var i=1;i<cells.length;i++){ vals.push(cells[i].textContent||''); }
        lines.push(vals.map(csvCell).join(','));
      });
      var blob=new Blob([lines.join('\r\n')],{type:'text/csv;charset=utf-8;'});
      var url=URL.createObjectURL(blob);
      var a=document.createElement('a');
      a.href=url;
      a.download='idx_research_comps.csv';
      document.body.appendChild(a);
      a.click();
      document.body.removeChild(a);
      setTimeout(function(){ URL.revokeObjectURL(url); },1000);
    });
  }
})();
