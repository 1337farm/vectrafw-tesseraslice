/* Zero-server localStorage snapshot gallery, markup viewer, and LLM HTML/prompt.md export
 * for static hosts (GitHub Pages) where tools/serve.py's /shots/* API is not running.
 * Exposed as window.__shotsLocal; never modifies viewer behavior when /shots/* responds OK.
 */
(function () {
  'use strict';

  var STORAGE_KEY = 'tesseraslice_shots_local_v1';
  var MAX_ITEMS = 24;
  var seq = 0;

  function nextId(hint) {
    seq += 1;
    var base = String(hint || 'viewer-snapshot')
      .replace(/\.[^.]+$/, '')
      .replace(/[^A-Za-z0-9._-]+/g, '-')
      .replace(/^-+|-+$/g, '')
      .slice(0, 64);
    return (base || 'viewer-snapshot') + '-' + seq + '.png';
  }

  function escHtml(s) {
    return String(s == null ? '' : s)
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;')
      .replace(/'/g, '&#39;');
  }

  function safeJsonForScript(obj) {
    return JSON.stringify(obj, null, 2).replace(/<\//g, '<\\/');
  }

  function loadAll() {
    try {
      if (typeof localStorage === 'undefined') return [];
      var raw = localStorage.getItem(STORAGE_KEY);
      if (!raw) return [];
      var arr = JSON.parse(raw);
      return Array.isArray(arr) ? arr : [];
    } catch (_) {
      return [];
    }
  }

  function saveAll(items) {
    try {
      if (typeof localStorage === 'undefined') {
        return { ok: false, error: 'localStorage is unavailable in this browser.' };
      }
      localStorage.setItem(STORAGE_KEY, JSON.stringify(items));
      return { ok: true };
    } catch (e) {
      var msg = (e && e.name === 'QuotaExceededError')
        ? 'Browser storage is full. Delete old snapshots in Shots and retry.'
        : String((e && e.message) || e);
      return { ok: false, error: msg };
    }
  }

  function getById(id) {
    var items = loadAll();
    for (var i = 0; i < items.length; i++) {
      if (items[i] && items[i].id === id) return items[i];
    }
    return null;
  }

  function removeById(id) {
    var next = loadAll().filter(function (s) { return s && s.id !== id; });
    return saveAll(next);
  }

  function clearAll() {
    return saveAll([]);
  }

  function saveNotes(id, notes, caption) {
    var items = loadAll();
    for (var i = 0; i < items.length; i++) {
      if (items[i] && items[i].id === id) {
        items[i].notes = Array.isArray(notes) ? notes : [];
        items[i].caption = String(caption == null ? '' : caption);
        return saveAll(items);
      }
    }
    return { ok: false, error: 'Snapshot not found.' };
  }

  function blobToDataUrl(blob) {
    return new Promise(function (resolve, reject) {
      if (typeof FileReader === 'undefined') {
        reject(new Error('FileReader unavailable'));
        return;
      }
      var fr = new FileReader();
      fr.onload = function () { resolve(String(fr.result || '')); };
      fr.onerror = function () { reject(fr.error || new Error('read failed')); };
      fr.readAsDataURL(blob);
    });
  }

  function loadImageFromUrl(url) {
    return new Promise(function (resolve, reject) {
      var img = new Image();
      img.onload = function () { resolve(img); };
      img.onerror = function () { reject(new Error('image decode failed')); };
      img.src = url;
    });
  }

  function compressDataUrl(dataUrl, quality) {
    return loadImageFromUrl(dataUrl).then(function (img) {
      var w = img.naturalWidth || img.width || 1280;
      var h = img.naturalHeight || img.height || 720;
      var maxSide = 1600;
      var scale = Math.min(1, maxSide / Math.max(w, h, 1));
      var cw = Math.max(1, Math.round(w * scale));
      var ch = Math.max(1, Math.round(h * scale));
      var c = document.createElement('canvas');
      c.width = cw;
      c.height = ch;
      var ctx = c.getContext('2d');
      ctx.fillStyle = '#0f172a';
      ctx.fillRect(0, 0, cw, ch);
      ctx.drawImage(img, 0, 0, cw, ch);
      return {
        dataUrl: c.toDataURL('image/jpeg', quality),
        w: w,
        h: h,
      };
    });
  }

  function saveShot(blob, filenameHint) {
    return blobToDataUrl(blob).then(function (rawUrl) {
      var dims = { w: 0, h: 0 };
      var chosenUrl = rawUrl;
      var prep = (typeof document !== 'undefined' && typeof Image !== 'undefined')
        ? loadImageFromUrl(rawUrl).then(function (img) {
            dims.w = img.naturalWidth || img.width || 0;
            dims.h = img.naturalHeight || img.height || 0;
            if (rawUrl.length > 1000000) {
              return compressDataUrl(rawUrl, 0.85).then(function (out) {
                chosenUrl = out.dataUrl;
              });
            }
          }).catch(function () {})
        : Promise.resolve();

      return prep.then(function () {
        var rec = {
          id: nextId(filenameHint),
          ts: new Date().toISOString(),
          source: 'local-storage',
          w: dims.w,
          h: dims.h,
          caption: '',
          notes: [],
          dataUrl: chosenUrl,
        };
        var items = loadAll();
        items.unshift(rec);
        while (items.length > MAX_ITEMS) items.pop();
        var res = saveAll(items);
        if (!res.ok && typeof document !== 'undefined' && typeof Image !== 'undefined') {
          return compressDataUrl(rawUrl, 0.68).then(function (out) {
            rec.dataUrl = out.dataUrl;
            items[0] = rec;
            var res2 = saveAll(items);
            if (!res2.ok) throw new Error(res2.error);
            return rec;
          });
        }
        if (!res.ok) throw new Error(res.error);
        return rec;
      });
    });
  }

  function buildPrompt(shot) {
    var s = shot || {};
    var notes = Array.isArray(s.notes) ? s.notes : [];
    var dims = (s.w && s.h) ? (s.w + 'x' + s.h + ' px') : 'unknown size';
    var lines = [
      '# TesseraSlice Viewer Snapshot Review',
      '',
      '- **Frame ID:** ' + (s.id || 'unknown'),
      '- **Captured:** ' + (s.ts || ''),
      '- **Dimensions:** ' + dims + ' (marks are in natural-pixel coordinates)',
      '- **Storage:** local browser storage (GitHub Pages / offline mode)',
    ];
    if (s.caption && String(s.caption).trim()) {
      lines.push('', '## Caption / Issue Summary', String(s.caption).trim());
    }
    if (notes.length > 0) {
      lines.push('', '## Marked-Up Annotations (' + notes.length + ')');
      notes.forEach(function (n, idx) {
        var num = idx + 1;
        if (n.type === 'pin') {
          lines.push(num + '. **[Pin @ (' + Math.round(n.x) + ', ' + Math.round(n.y) + ') px]** ' + (n.text || '(no note)'));
        } else if (n.type === 'rect') {
          lines.push(num + '. **[Box @ (' + Math.round(n.x) + ', ' + Math.round(n.y) + '), ' + Math.round(n.w) + 'x' + Math.round(n.h) + ' px]** ' + (n.text || 'Highlighted region'));
        } else {
          var pts = Array.isArray(n.points) ? n.points.length : 0;
          lines.push(num + '. **[Freehand mark, ' + pts + ' pts]** ' + (n.text || 'Circled/marked region'));
        }
      });
    }
    lines.push(
      '',
      '## Review Instructions',
      'Inspect the embedded marked-up image (in the downloaded HTML bundle) and the structured annotation JSON above. Diagnose each highlighted rendering, geometry, seam, or slicer defect and propose a minimal fix.'
    );
    return lines.join('\n');
  }

  function buildMarkedUpHtml(shot, compositeDataUrl) {
    var s = shot || {};
    var imgSrc = compositeDataUrl || s.dataUrl || '';
    var promptText = buildPrompt(s);
    var payload = {
      schema: 'tesseraslice-shot-v1',
      id: s.id || '',
      ts: s.ts || '',
      source: s.source || 'local-storage',
      natural_width: s.w || 0,
      natural_height: s.h || 0,
      caption: s.caption || '',
      notes: Array.isArray(s.notes) ? s.notes : [],
    };
    var safeTitle = escHtml(s.id || 'TesseraSlice Snapshot');
    var safePrompt = escHtml(promptText);
    var safeJson = safeJsonForScript(payload);
    return [
      '<!DOCTYPE html>',
      '<html lang="en">',
      '<head>',
      '<meta charset="utf-8" />',
      '<meta name="viewport" content="width=device-width,initial-scale=1" />',
      '<title>TesseraSlice Shot &mdash; ' + safeTitle + '</title>',
      '<style>',
      'body{font-family:system-ui,-apple-system,sans-serif;margin:20px;background:#0f172a;color:#e2e8f0;line-height:1.45}',
      'h1{font-size:17px;margin:0 0 4px}',
      '.meta{font-size:12px;color:#94a3b8;margin-bottom:14px}',
      '.card{background:#1e293b;border:1px solid #334155;border-radius:8px;padding:12px;margin-bottom:14px}',
      'img.shot{max-width:100%;height:auto;display:block;border-radius:4px;border:1px solid #334155;background:#020617}',
      'pre{background:#020617;color:#e2e8f0;padding:10px;border-radius:6px;overflow:auto;font-size:12px;white-space:pre-wrap;max-height:360px}',
      'button{background:#38bdf8;color:#0f172a;border:0;border-radius:5px;padding:6px 12px;font-size:12px;font-weight:600;cursor:pointer}',
      'summary{cursor:pointer;font-weight:600;font-size:13px}',
      '</style>',
      '</head>',
      '<body>',
      '<h1>' + safeTitle + '</h1>',
      '<div class="meta">Captured ' + escHtml(s.ts || '') + ' &middot; ' + (s.w || 0) + 'x' + (s.h || 0) + ' px &middot; Marks: ' + payload.notes.length + '</div>',
      '<div class="card"><img class="shot" src="' + escHtml(imgSrc) + '" alt="Marked-up TesseraSlice snapshot" /></div>',
      '<div class="card">',
      '<div style="display:flex;justify-content:space-between;align-items:center;margin-bottom:8px;">',
      '<strong>LLM Review Prompt</strong>',
      '<button type="button" id="ts-copy-btn">Copy Prompt</button>',
      '</div>',
      '<pre id="ts-prompt-box">' + safePrompt + '</pre>',
      '</div>',
      '<details class="card"><summary>Marked-Up Annotation JSON</summary><pre>' + escHtml(safeJson) + '</pre></details>',
      '<script type="application/json" id="tesseraslice-shot-data">' + safeJson + '</script>',
      '<script>',
      '(function(){var b=document.getElementById("ts-copy-btn"),p=document.getElementById("ts-prompt-box");if(b&&p){b.addEventListener("click",function(){var t=p.textContent||"";if(navigator.clipboard&&navigator.clipboard.writeText){navigator.clipboard.writeText(t).then(function(){b.textContent="Copied!";});}});}})();',
      '</script>',
      '</body>',
      '</html>',
    ].join('\n');
  }

  function triggerDownload(filename, content, mimeType) {
    var blob = new Blob([content], { type: mimeType });
    var url = URL.createObjectURL(blob);
    var a = document.createElement('a');
    a.href = url;
    a.download = filename;
    document.body.appendChild(a);
    a.click();
    a.remove();
    setTimeout(function () { URL.revokeObjectURL(url); }, 1000);
  }

  function drawAnnotations(ctx, w, h, notes, scaleX, scaleY) {
    if (!Array.isArray(notes)) return;
    var sx = scaleX || 1;
    var sy = scaleY || 1;
    notes.forEach(function (n, idx) {
      var color = n.color || '#e11d48';
      ctx.save();
      ctx.strokeStyle = color;
      ctx.fillStyle = color;
      ctx.lineWidth = Math.max(2, Math.round(Math.max(w, h) / 400));
      ctx.lineCap = 'round';
      ctx.lineJoin = 'round';
      if (n.type === 'pen' && Array.isArray(n.points) && n.points.length > 1) {
        ctx.beginPath();
        ctx.moveTo(n.points[0].x * sx, n.points[0].y * sy);
        for (var i = 1; i < n.points.length; i++) {
          ctx.lineTo(n.points[i].x * sx, n.points[i].y * sy);
        }
        ctx.stroke();
      } else if (n.type === 'rect') {
        var rx = n.x * sx;
        var ry = n.y * sy;
        var rw = n.w * sx;
        var rh = n.h * sy;
        ctx.fillStyle = color + '26';
        ctx.fillRect(rx, ry, rw, rh);
        ctx.strokeRect(rx, ry, rw, rh);
      } else if (n.type === 'pin') {
        var px = n.x * sx;
        var py = n.y * sy;
        var r = Math.max(12, Math.round(Math.max(w, h) / 72));
        ctx.beginPath();
        ctx.arc(px, py, r, 0, Math.PI * 2);
        ctx.fill();
        ctx.strokeStyle = '#ffffff';
        ctx.lineWidth = 2;
        ctx.stroke();
        ctx.fillStyle = '#ffffff';
        ctx.font = 'bold ' + Math.max(11, Math.round(r * 1.1)) + 'px system-ui, sans-serif';
        ctx.textAlign = 'center';
        ctx.textBaseline = 'middle';
        ctx.fillText(String(idx + 1), px, py + 0.5);
      }
      ctx.restore();
    });
  }

  function renderComposite(shot) {
    if (!shot || !shot.dataUrl) return Promise.resolve('');
    if (!Array.isArray(shot.notes) || shot.notes.length === 0) return Promise.resolve(shot.dataUrl);
    return loadImageFromUrl(shot.dataUrl).then(function (img) {
      var cw = img.naturalWidth || img.width || shot.w || 1280;
      var ch = img.naturalHeight || img.height || shot.h || 720;
      var c = document.createElement('canvas');
      c.width = cw;
      c.height = ch;
      var ctx = c.getContext('2d');
      ctx.drawImage(img, 0, 0, cw, ch);
      var sx = (shot.w > 0) ? (cw / shot.w) : 1;
      var sy = (shot.h > 0) ? (ch / shot.h) : 1;
      drawAnnotations(ctx, cw, ch, shot.notes, sx, sy);
      return c.toDataURL('image/png');
    }).catch(function () { return shot.dataUrl; });
  }

  function downloadHtml(id, preRenderedUrl) {
    var shot = getById(id);
    if (!shot) return Promise.resolve(false);
    var baseName = shot.id.replace(/\.png$/i, '');
    var p = preRenderedUrl ? Promise.resolve(preRenderedUrl) : renderComposite(shot);
    return p.then(function (url) {
      triggerDownload(baseName + '-marked-up.html', buildMarkedUpHtml(shot, url), 'text/html;charset=utf-8');
      return true;
    });
  }

  function downloadPrompt(id) {
    var shot = getById(id);
    if (!shot) return false;
    var baseName = shot.id.replace(/\.png$/i, '');
    triggerDownload(baseName + '-prompt.md', buildPrompt(shot), 'text/markdown;charset=utf-8');
    return true;
  }

  function copyPrompt(id, btnEl) {
    var shot = getById(id);
    if (!shot) return Promise.resolve(false);
    var txt = buildPrompt(shot);
    if (typeof navigator !== 'undefined' && navigator.clipboard && navigator.clipboard.writeText) {
      return navigator.clipboard.writeText(txt).then(function () {
        if (btnEl) {
          var prev = btnEl.textContent;
          btnEl.textContent = 'Copied!';
          setTimeout(function () { btnEl.textContent = prev; }, 1400);
        }
        return true;
      }).catch(function () { return false; });
    }
    return Promise.resolve(false);
  }

  function ensureStyles() {
    if (typeof document === 'undefined' || document.getElementById('ts-shots-local-css')) return;
    var st = document.createElement('style');
    st.id = 'ts-shots-local-css';
    st.textContent = [
      '.ts-sl-overlay,.ts-sl-overlay *{box-sizing:border-box}',
      '.ts-sl-overlay{position:fixed;inset:0;width:100%;height:100%;max-width:100vw;max-height:100vh;max-height:100dvh;z-index:99999;background:rgba(2,6,23,.86);display:flex;align-items:center;justify-content:center;padding:12px;overflow:hidden;font-family:system-ui,-apple-system,sans-serif;color:#e6edf3}',
      '.ts-sl-card{background:#10141c;border:1px solid #2b3547;border-radius:10px;width:100%;max-width:1180px;height:100%;max-height:100%;min-width:0;min-height:0;display:flex;flex-direction:column;overflow:hidden;box-shadow:0 24px 64px rgba(0,0,0,.65)}',
      '.ts-sl-head{flex:0 0 auto;display:flex;flex-wrap:nowrap;align-items:center;justify-content:space-between;gap:8px;padding:8px 12px;background:#161c28;border-bottom:1px solid #2b3547;min-width:0}',
      '.ts-sl-title{flex:1 1 auto;min-width:0;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;font-size:13.5px;line-height:1.2}',
      '.ts-sl-head .ts-sl-row{flex:0 0 auto;flex-wrap:nowrap}',
      '.ts-sl-row{display:flex;flex-wrap:wrap;align-items:center;gap:6px}',
      '.ts-sl-btn{background:rgba(139,233,253,.08);color:#cdd6f4;border:1px solid #334155;border-radius:6px;padding:5px 10px;font-size:12px;font-weight:600;cursor:pointer;white-space:nowrap}',
      '.ts-sl-btn:hover{background:rgba(139,233,253,.18);border-color:rgba(139,233,253,.45);color:#fff}',
      '.ts-sl-btn.primary{background:rgba(77,111,255,.28);border-color:#4d6fff;color:#eef2ff;font-weight:600}',
      '.ts-sl-btn.primary:hover{background:rgba(77,111,255,.42)}',
      '.ts-sl-btn.active{background:#8be9fd;border-color:#8be9fd;color:#0f172a;font-weight:600}',
      '.ts-sl-btn.danger{background:rgba(127,29,29,.6);border-color:#991b1b;color:#fecaca}',
      '.ts-sl-btn.danger:hover{background:#991b1b;color:#fff}',
      '.ts-sl-swatch{width:18px;height:18px;border-radius:50%;border:2px solid transparent;cursor:pointer;padding:0}',
      '.ts-sl-swatch.active{border-color:#fff;transform:scale(1.12)}',
      '.ts-sl-scroll{flex:1 1 0%;height:0;min-height:0;min-width:0;overflow-y:auto;overflow-x:hidden;-webkit-overflow-scrolling:touch;overscroll-behavior:contain;touch-action:pan-y;padding:12px}',
      '.ts-sl-grid{display:grid;grid-template-columns:repeat(auto-fill,minmax(220px,1fr));gap:12px;align-content:start}',
      '.ts-sl-item{background:#161c28;border:1px solid #2b3547;border-radius:8px;overflow:hidden;display:flex;flex-direction:column;min-width:0}',
      '.ts-sl-item img{width:100%;height:230px;object-fit:cover;background:#090d14;cursor:pointer;display:block}',
      '.ts-sl-item-body{padding:9px;display:flex;flex-direction:column;gap:6px;font-size:11.5px}',
      '.ts-sl-sub{color:#94a3b8;font-size:10.5px}',
      '.ts-sl-vbody{flex:1 1 0%;min-height:0;min-width:0;display:grid;grid-template-columns:1fr 300px;overflow:hidden}',
      '.ts-sl-cwrap{min-height:0;min-width:0;overflow:auto;-webkit-overflow-scrolling:touch;background:#090d14;display:flex;align-items:flex-start;justify-content:center;padding:12px}',
      '.ts-sl-cwrap canvas{max-width:100%;height:auto;cursor:crosshair;touch-action:none;border:1px solid #2b3547;background:#000}',
      '.ts-sl-side{min-height:0;min-width:0;background:#161c28;border-left:1px solid #2b3547;padding:12px;display:flex;flex-direction:column;gap:8px;overflow-y:auto;-webkit-overflow-scrolling:touch}',
      '.ts-sl-side textarea{width:100%;background:#0f172a;color:#f1f5f9;border:1px solid #334155;border-radius:6px;padding:7px;font-size:12px;resize:vertical;font-family:inherit}',
      '.ts-sl-ann{display:flex;justify-content:space-between;align-items:center;gap:6px;background:#0f172a;border:1px solid #2b3547;border-radius:4px;padding:5px 7px;font-size:11px}',
      '.ts-sl-empty{padding:28px;text-align:center;color:#94a3b8;font-size:13px;grid-column:1/-1}',
      '@media(max-width:820px){.ts-sl-overlay{padding:6px}.ts-sl-scroll{padding:8px}.ts-sl-grid{grid-template-columns:repeat(2,minmax(0,1fr));gap:8px}.ts-sl-item img{height:200px}.ts-sl-item-body{padding:7px;gap:5px}.ts-sl-item-body .ts-sl-btn{padding:4px 7px;font-size:11px}.ts-sl-vbody{grid-template-columns:1fr;grid-template-rows:minmax(0,1fr) auto}.ts-sl-side{border-left:0;border-top:1px solid #2b3547;max-height:42dvh}}'
    ].join('');
    document.head.appendChild(st);
  }

  function closeOverlays() {
    if (typeof document === 'undefined') return;
    document.querySelectorAll('.ts-sl-overlay').forEach(function (el) { el.remove(); });
  }

  function openGallery() {
    if (typeof document === 'undefined') return;
    ensureStyles();
    closeOverlays();
    var ov = document.createElement('div');
    ov.className = 'ts-sl-overlay';
    var card = document.createElement('div');
    card.className = 'ts-sl-card';
    ov.appendChild(card);
    document.body.appendChild(ov);

    function render() {
      var items = loadAll();
      var gridHtml = items.length === 0
        ? '<div class="ts-sl-empty">No local snapshots saved yet. Click <b>Shot</b> in the viewer toolbar to capture and save directly to browser localStorage.</div>'
        : items.map(function (s) {
            var marks = Array.isArray(s.notes) ? s.notes.length : 0;
            var ts = escHtml((s.ts || '').replace('T', ' ').slice(0, 16));
            return '<div class="ts-sl-item" data-id="' + escHtml(s.id) + '">' +
              '<img src="' + escHtml(s.dataUrl || '') + '" data-act="open" alt="' + escHtml(s.id) + '" />' +
              '<div class="ts-sl-item-body">' +
              '<div style="font-weight:600;word-break:break-all">' + escHtml(s.id) + '</div>' +
              '<div class="ts-sl-sub">' + (s.w || 0) + 'x' + (s.h || 0) + ' px &middot; ' + marks + ' mark' + (marks === 1 ? '' : 's') + ' &middot; ' + ts + '</div>' +
              '<div class="ts-sl-row">' +
              '<button type="button" class="ts-sl-btn primary" data-act="open">View / Markup</button>' +
              '<button type="button" class="ts-sl-btn" data-act="html">HTML</button>' +
              '<button type="button" class="ts-sl-btn" data-act="prompt">prompt.md</button>' +
              '<button type="button" class="ts-sl-btn danger" data-act="del">Del</button>' +
              '</div></div></div>';
          }).join('');

      card.innerHTML =
        '<div class="ts-sl-head">' +
        '<div class="ts-sl-title"><strong>Shots</strong> <span class="ts-sl-sub">(' + items.length + ')</span></div>' +
        '<div class="ts-sl-row">' +
        '<button type="button" class="ts-sl-btn danger" data-top="clear">Clear</button>' +
        '<button type="button" class="ts-sl-btn" data-top="close">Close</button>' +
        '</div></div>' +
        '<div class="ts-sl-scroll"><div class="ts-sl-grid">' + gridHtml + '</div></div>';

      card.querySelector('[data-top="close"]').addEventListener('click', closeOverlays);
      card.querySelector('[data-top="clear"]').addEventListener('click', function () {
        if (loadAll().length === 0) return;
        if (!window.confirm('Delete all locally saved snapshots?')) return;
        clearAll();
        render();
      });
      card.querySelectorAll('.ts-sl-item').forEach(function (el) {
        var id = el.dataset.id;
        el.addEventListener('click', function (ev) {
          var act = ev.target && ev.target.dataset && ev.target.dataset.act;
          if (act === 'open') openViewer(id);
          else if (act === 'html') downloadHtml(id);
          else if (act === 'prompt') downloadPrompt(id);
          else if (act === 'del') { removeById(id); render(); }
        });
      });
    }

    ov.addEventListener('click', function (ev) { if (ev.target === ov) closeOverlays(); });
    render();
  }

  function openViewer(id) {
    if (typeof document === 'undefined') return;
    var shot = getById(id);
    if (!shot) { openGallery(); return; }
    ensureStyles();
    closeOverlays();

    var notes = Array.isArray(shot.notes) ? shot.notes.map(function (n) { return Object.assign({}, n); }) : [];
    var tool = 'pin';
    var color = '#e11d48';
    var drawing = false;
    var curStroke = null;
    var rectStart = null;
    var baseImg = null;

    var ov = document.createElement('div');
    ov.className = 'ts-sl-overlay';
    var card = document.createElement('div');
    card.className = 'ts-sl-card';
    card.innerHTML =
      '<div class="ts-sl-head">' +
      '<div><strong>' + escHtml(shot.id) + '</strong> <span class="ts-sl-sub">' + (shot.w || 0) + 'x' + (shot.h || 0) + ' px (localStorage)</span></div>' +
      '<div class="ts-sl-row">' +
      '<button type="button" class="ts-sl-btn active" data-tool="pin">Pin</button>' +
      '<button type="button" class="ts-sl-btn" data-tool="rect">Box</button>' +
      '<button type="button" class="ts-sl-btn" data-tool="pen">Pen</button>' +
      '<button type="button" class="ts-sl-swatch active" data-color="#e11d48" style="background:#e11d48" title="Red"></button>' +
      '<button type="button" class="ts-sl-swatch" data-color="#d97706" style="background:#d97706" title="Amber"></button>' +
      '<button type="button" class="ts-sl-swatch" data-color="#2563eb" style="background:#2563eb" title="Blue"></button>' +
      '<button type="button" class="ts-sl-btn" data-act="undo">Undo</button>' +
      '<button type="button" class="ts-sl-btn" data-act="clear">Clear</button>' +
      '<button type="button" class="ts-sl-btn" data-act="gallery">All Shots</button>' +
      '<button type="button" class="ts-sl-btn" data-act="close">Close</button>' +
      '</div></div>' +
      '<div class="ts-sl-vbody">' +
      '<div class="ts-sl-cwrap"><canvas></canvas></div>' +
      '<div class="ts-sl-side">' +
      '<label style="font-size:11px;color:#94a3b8;font-weight:600">Caption / Issue Summary</label>' +
      '<textarea rows="3" placeholder="Describe what looks wrong for the LLM...">' + escHtml(shot.caption || '') + '</textarea>' +
      '<div style="font-size:11px;color:#94a3b8;font-weight:600">Marks</div>' +
      '<div data-ann-list style="display:flex;flex-direction:column;gap:4px;max-height:180px;overflow:auto"></div>' +
      '<div style="display:flex;flex-direction:column;gap:6px;margin-top:6px">' +
      '<button type="button" class="ts-sl-btn primary" data-act="save">Save Markup</button>' +
      '<button type="button" class="ts-sl-btn" data-act="dl-html">Download HTML (Image + JSON)</button>' +
      '<button type="button" class="ts-sl-btn" data-act="copy-prompt">Copy LLM Prompt</button>' +
      '<button type="button" class="ts-sl-btn" data-act="dl-prompt">Download prompt.md</button>' +
      '</div>' +
      '<div data-status style="font-size:10.5px;color:#94a3b8"></div>' +
      '</div></div>';

    ov.appendChild(card);
    document.body.appendChild(ov);

    var canvas = card.querySelector('canvas');
    var ctx = canvas.getContext('2d');
    var ta = card.querySelector('textarea');
    var annList = card.querySelector('[data-ann-list]');
    var statusEl = card.querySelector('[data-status]');

    function persist() {
      var res = saveNotes(shot.id, notes, ta.value);
      statusEl.textContent = res.ok ? 'Saved to localStorage.' : res.error;
      return res;
    }

    function redraw(preview) {
      if (!baseImg) return;
      ctx.clearRect(0, 0, canvas.width, canvas.height);
      ctx.drawImage(baseImg, 0, 0, canvas.width, canvas.height);
      var sx = (shot.w > 0) ? (canvas.width / shot.w) : 1;
      var sy = (shot.h > 0) ? (canvas.height / shot.h) : 1;
      drawAnnotations(ctx, canvas.width, canvas.height, notes, sx, sy);
      if (preview) drawAnnotations(ctx, canvas.width, canvas.height, [preview], sx, sy);
    }

    function renderList() {
      if (notes.length === 0) {
        annList.innerHTML = '<div style="font-size:11px;color:#64748b">No marks yet. Click or drag on the image.</div>';
        return;
      }
      annList.innerHTML = notes.map(function (n, idx) {
        var lbl = escHtml(n.text || (n.type === 'rect' ? 'Box' : n.type === 'pen' ? 'Freehand' : 'Pin'));
        return '<div class="ts-sl-ann"><span><b>#' + (idx + 1) + '</b> [' + escHtml(n.type) + '] ' + lbl + '</span><button type="button" class="ts-sl-btn danger" data-del-n="' + idx + '" style="padding:1px 6px;font-size:10px">&times;</button></div>';
      }).join('');
    }

    function natCoords(ev) {
      var rect = canvas.getBoundingClientRect();
      var nx = Math.max(0, Math.min(1, (ev.clientX - rect.left) / Math.max(1, rect.width)));
      var ny = Math.max(0, Math.min(1, (ev.clientY - rect.top) / Math.max(1, rect.height)));
      return { x: nx * (shot.w || canvas.width), y: ny * (shot.h || canvas.height) };
    }

    canvas.addEventListener('pointerdown', function (ev) {
      if (!baseImg) return;
      var pt = natCoords(ev);
      if (tool === 'pin') {
        var text = window.prompt('Pin note (issue description):', '') || '';
        notes.push({ type: 'pin', x: pt.x, y: pt.y, color: color, text: text.trim() });
        renderList();
        redraw(null);
        persist();
        return;
      }
      drawing = true;
      if (tool === 'pen') curStroke = { type: 'pen', color: color, points: [pt], text: '' };
      else if (tool === 'rect') rectStart = pt;
    });

    canvas.addEventListener('pointermove', function (ev) {
      if (!drawing || !baseImg) return;
      var pt = natCoords(ev);
      if (tool === 'pen' && curStroke) {
        curStroke.points.push(pt);
        redraw(curStroke);
      } else if (tool === 'rect' && rectStart) {
        redraw({
          type: 'rect',
          x: Math.min(rectStart.x, pt.x),
          y: Math.min(rectStart.y, pt.y),
          w: Math.abs(pt.x - rectStart.x),
          h: Math.abs(pt.y - rectStart.y),
          color: color,
        });
      }
    });

    function finishDraw(ev) {
      if (!drawing) return;
      drawing = false;
      if (tool === 'pen' && curStroke && curStroke.points.length > 1) {
        notes.push(curStroke);
        renderList();
        redraw(null);
        persist();
      } else if (tool === 'rect' && rectStart) {
        var pt = natCoords(ev);
        var rw = Math.abs(pt.x - rectStart.x);
        var rh = Math.abs(pt.y - rectStart.y);
        if (rw > 4 && rh > 4) {
          notes.push({
            type: 'rect',
            x: Math.min(rectStart.x, pt.x),
            y: Math.min(rectStart.y, pt.y),
            w: rw,
            h: rh,
            color: color,
            text: '',
          });
          renderList();
          redraw(null);
          persist();
        }
      }
      curStroke = null;
      rectStart = null;
    }

    canvas.addEventListener('pointerup', finishDraw);
    canvas.addEventListener('pointercancel', finishDraw);

    card.querySelectorAll('[data-tool]').forEach(function (btn) {
      btn.addEventListener('click', function () {
        card.querySelectorAll('[data-tool]').forEach(function (b) { b.classList.remove('active'); });
        btn.classList.add('active');
        tool = btn.dataset.tool;
      });
    });

    card.querySelectorAll('[data-color]').forEach(function (btn) {
      btn.addEventListener('click', function () {
        card.querySelectorAll('[data-color]').forEach(function (b) { b.classList.remove('active'); });
        btn.classList.add('active');
        color = btn.dataset.color;
      });
    });

    annList.addEventListener('click', function (ev) {
      var di = ev.target && ev.target.dataset && ev.target.dataset.delN;
      if (di !== undefined) {
        notes.splice(Number(di), 1);
        renderList();
        redraw(null);
        persist();
      }
    });

    card.addEventListener('click', function (ev) {
      var act = ev.target && ev.target.dataset && ev.target.dataset.act;
      if (!act) return;
      if (act === 'close') closeOverlays();
      else if (act === 'gallery') openGallery();
      else if (act === 'undo') { notes.pop(); renderList(); redraw(null); persist(); }
      else if (act === 'clear') { notes = []; renderList(); redraw(null); persist(); }
      else if (act === 'save') persist();
      else if (act === 'dl-html') {
        persist();
        var comp = baseImg ? canvas.toDataURL('image/png') : shot.dataUrl;
        downloadHtml(shot.id, comp);
        statusEl.textContent = 'Downloaded marked-up HTML bundle.';
      } else if (act === 'copy-prompt') {
        persist();
        copyPrompt(shot.id, ev.target).then(function (ok) {
          statusEl.textContent = ok ? 'Prompt copied to clipboard.' : 'Clipboard blocked — use Download prompt.md.';
        });
      } else if (act === 'dl-prompt') {
        persist();
        downloadPrompt(shot.id);
        statusEl.textContent = 'Downloaded prompt.md.';
      }
    });

    ov.addEventListener('click', function (ev) { if (ev.target === ov) closeOverlays(); });
    renderList();

    loadImageFromUrl(shot.dataUrl).then(function (img) {
      baseImg = img;
      canvas.width = img.naturalWidth || img.width || shot.w || 1280;
      canvas.height = img.naturalHeight || img.height || shot.h || 720;
      if (!shot.w || !shot.h) {
        shot.w = canvas.width;
        shot.h = canvas.height;
      }
      redraw(null);
    }).catch(function () {
      statusEl.textContent = 'Failed to decode stored snapshot image.';
    });
  }

  window.__shotsLocal = {
    STORAGE_KEY: STORAGE_KEY,
    list: loadAll,
    get: getById,
    remove: removeById,
    clearAll: clearAll,
    saveNotes: saveNotes,
    saveShot: saveShot,
    buildPrompt: buildPrompt,
    buildMarkedUpHtml: buildMarkedUpHtml,
    downloadHtml: downloadHtml,
    downloadPrompt: downloadPrompt,
    copyPrompt: copyPrompt,
    openGallery: openGallery,
    openViewer: openViewer,
  };
})();
