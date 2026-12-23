/* Partial navigation for the persistent shell.
 *
 * Swaps #main-content from a full server-rendered page without reloading the
 * document, so the topbar, halftone canvas, job indicator and their listeners
 * survive. Progressive enhancement: every link still works as a normal href
 * (direct URL entry, Ctrl/Cmd-click, downloads, POST forms are untouched).
 *
 * Server contract: send "X-Partial: 1" and the response body is the fragment
 * for #main-content (plus an optional <meta name="idx-nav-title">).
 */
(function () {
  'use strict';
  var MAIN = 'main#main-content';
  var inflight = null;
  var lastNav = 0;

  function main() { return document.querySelector(MAIN); }

  function isPartialLink(a, e) {
    if (!a || !a.href) return false;
    if (e && (e.ctrlKey || e.metaKey || e.shiftKey || e.altKey || e.button !== 0)) return false;
    if (a.target && a.target !== '_self') return false;
    if (a.hasAttribute('download')) return false;
    if (a.getAttribute('data-nav') === 'full') return false;
    if (a.getAttribute('data-nav') === 'partial') return true;
    // Default: same-origin HTML page links are swapped; files/downloads are not.
    var url;
    try { url = new URL(a.href, location.href); } catch (_) { return false; }
    if (url.origin !== location.origin) return false;
    if (url.pathname.indexOf('/api/') === 0) return false;
    if (/\.(pdf|xlsx?|csv|json|txt|woff2?|svg|png|jpe?g)$/i.test(url.pathname)) return false;
    // Token-bearing downloads and exports: these are navigated by the browser
    // directly (they set headers / trigger a file save), never swapped in as a
    // partial fragment.
    var p = url.pathname;
    if (p === '/report' || p.indexOf('/report/') === 0) return false;
    if (p === '/report-pdf' || p.indexOf('/report-pdf/') === 0) return false;
    if (p === '/model' || p.indexOf('/model/') === 0) return false;
    if (p.indexOf('/pdf/') === 0 || p.indexOf('/filing-pdf/') === 0) return false;
    if (url.hash && url.pathname === location.pathname && url.search === location.search) return false;
    return true;
  }

  function setActive(url) {
    document.querySelectorAll('a[data-nav-active]').forEach(function (a) {
      var u;
      try { u = new URL(a.href, location.href); } catch (_) { return; }
      var on = u.pathname === url.pathname;
      a.classList.toggle('active', on);
      if (on) a.setAttribute('aria-current', 'page');
      else a.setAttribute('aria-current', 'false');
    });
  }

  function runScripts(container) {
    container.querySelectorAll('script').forEach(function (old) {
      var s = document.createElement('script');
      for (var i = 0; i < old.attributes.length; i++) {
        s.setAttribute(old.attributes[i].name, old.attributes[i].value);
      }
      s.textContent = old.textContent;
      old.parentNode.replaceChild(s, old);
    });
  }

  function swap(html, url, push) {
    var m = main();
    if (!m) { location.href = url.href; return; }
    var doc = new DOMParser().parseFromString(html, 'text/html');
    var next = doc.querySelector(MAIN);
    if (!next) { location.href = url.href; return; }
    m.innerHTML = next.innerHTML;
    m.setAttribute('data-path', url.pathname + url.search);
    runScripts(m);
    if (push) history.pushState({ idxNav: 1 }, '', url.href);
    var title = doc.querySelector('meta[name="idx-nav-title"]');
    document.title = (title && title.getAttribute('content')) || (doc.title || document.title);
    setActive(url);
    window.scrollTo(0, 0);
    document.dispatchEvent(new CustomEvent('idx:navigated', { detail: { url: url.href } }));
  }

  function navigate(href, opts) {
    opts = opts || {};
    var url;
    try { url = new URL(href, location.href); } catch (_) { location.href = href; return; }
    var now = Date.now();
    if (now - lastNav < 120) return;
    lastNav = now;
    if (inflight) { try { inflight.abort(); } catch (_) {} }
    var ctrl = window.AbortController ? new AbortController() : null;
    inflight = ctrl;
    var m = main();
    if (m) m.classList.add('is-navigating');
    fetch(url.href, {
      credentials: 'same-origin',
      signal: ctrl ? ctrl.signal : undefined,
      headers: { 'X-Partial': '1', 'Accept': 'text/html' }
    }).then(function (r) {
      var ct = r.headers.get('content-type') || '';
      if (!r.ok || ct.indexOf('text/html') === -1) { location.href = url.href; return null; }
      return r.text();
    }).then(function (html) {
      if (html === null || html === undefined) return;
      swap(html, url, opts.push !== false);
    }).catch(function (err) {
      if (err && err.name === 'AbortError') return;
      location.href = url.href;
    }).finally(function () {
      inflight = null;
      var mm = main();
      if (mm) mm.classList.remove('is-navigating');
    });
  }

  document.addEventListener('click', function (e) {
    if (e.defaultPrevented) return;
    var a = e.target && e.target.closest ? e.target.closest('a[href]') : null;
    if (!isPartialLink(a, e)) return;
    e.preventDefault();
    navigate(a.href, { push: true });
  });

  window.addEventListener('popstate', function () {
    navigate(location.href, { push: false });
  });

  window.IDXNav = {
    navigate: navigate,
    refresh: function () { navigate(location.href, { push: false }); }
  };
})();
