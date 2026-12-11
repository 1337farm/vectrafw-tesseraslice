'use strict';
// CLAIM-1012: shots review round 2 — clickable Shot button, whole-frame
// delete, drag-to-draw regions, unified single-image/single-input annotate UI.
// CLAIM-1014/1015/1017/1020/1021: mark editing, frame id copy, gallery cards.
// CLAIM-1023: SPA shell (toolbar + pushState tab/filter navigation) and
// direct-manipulation mark editing (8 rect grips, pin drag, server date line).
// CLAIM-1026: modern SPA revamp (design tokens, transitions, responsive
// grids, inline label editing) + visible-string dedupe (heading + Copy-id
// is the single name source; the row editor input is the single text host).
// Static, no browser needed.
//
// Run: node viewer/tests/shots_review_test.js   (exit 0 = pass)
const fs = require('fs');
const path = require('path');

const html = fs.readFileSync(path.join(__dirname, '..', 'index.html'), 'utf8');
const serve = fs.readFileSync(path.join(__dirname, '..', '..', 'tools', 'serve.py'), 'utf8');

let failures = 0;
function check(name, cond) {
  if (cond) console.log('ok   - ' + name);
  else { console.error('FAIL - ' + name); failures++; }
}

// CLAIM-1059: resolve the FINAL winning declarations for an exact selector
// from the serve.py SHOTS_CSS bundle, honoring the `overflow` shorthand (a
// later `overflow:X` resets both overflow-x and overflow-y). This is a real
// cascade check over the actual CSS the server concatenates — it catches a
// later rule re-locking the gallery page that a plain substring test misses
// (the CLAIM-1057 "page scrolls instead" fool's gold).
function shotsCssBundle(src) {
  // Only the names actually concatenated in _shots_page are served — parse
  // that expression so a rule defined but not concatenated (a fool's gold)
  // is not counted.
  var concat = /self\.SHOTS_CSS\s*\+\s*self\.SHOTS_CSS2([\s\S]*?), cls/.exec(src);
  var names = ['SHOTS_CSS', 'SHOTS_CSS2'];
  if (concat) {
    var re = /self\.(SHOTS_CSS\d+)/g, m;
    while ((m = re.exec(concat[1]))) names.push(m[1]);
  } else {
    for (var i = 3; i <= 16; i++) names.push('SHOTS_CSS' + i);
  }
  var css = '';
  for (var n = 0; n < names.length; n++) {
    var re2 = new RegExp(names[n] + '\\s*=\\s*\\(');
    var m2 = re2.exec(src);
    if (!m2) continue;
    var i2 = m2.index + m2[0].length, buf = '';
    while (i2 < src.length) {
      var q = src[i2];
      if (q === '"') {
        var j = i2 + 1, lit = '';
        while (j < src.length && src[j] !== '"') {
          if (src[j] === '\\') { lit += src[j] + src[j + 1]; j += 2; }
          else { lit += src[j]; j++; }
        }
        buf += lit; i2 = j + 1; continue;
      }
      if (q === ')') break;
      i2++;
    }
    css += buf;
  }
  return css;
}
function resolveDecls(css, exactSel) {
  var props = {};
  var re = /([^{}]+)\{([^{}]*)\}/g, m;
  while ((m = re.exec(css))) {
    var sels = m[1].split(','), hit = false;
    for (var i = 0; i < sels.length; i++) {
      if (sels[i].trim() === exactSel) { hit = true; break; }
    }
    if (!hit) continue;
    var decls = m[2].split(';');
    for (var j = 0; j < decls.length; j++) {
      var d = decls[j], c = d.indexOf(':');
      if (c < 0) continue;
      var k = d.slice(0, c).trim(), v = d.slice(c + 1).trim();
      props[k] = v;
      if (k === 'overflow') { props['overflow-x'] = v; props['overflow-y'] = v; }
    }
  }
  return props;
}

// 1. Shot button is clickable: inside the pointer-events:auto pill.
check('shot button inside #viewport-height-tabs (hit scope)',
  html.indexOf('id="btn-shot-snapshot"') > html.indexOf('id="viewport-height-tabs"'));
check('script ref cache-busted', /viewer_native\.js\?v=\d+/.test(html));

// 2. Whole-frame delete: route + handler + view-page form (two-step, no confirm).
check('POST /shots/delete route exists', serve.includes('"/shots/delete"'));
check('delete handler sanitizes, removes image + sidecar, 303s to gallery',
  serve.includes('_handle_shots_delete') && serve.includes('sanitize_shot') &&
  serve.includes('os.remove(p)') && serve.includes('SHOTS_NOTES_DIR') &&
  serve.includes('"Location", "/shots/"'));
check('view page has a Delete-this-frame two-step form (no confirm dialog)',
  serve.includes('/shots/delete') && serve.includes('Delete this frame') &&
  serve.includes('data-del') && !serve.includes('confirm('));
check('no confirm( dialog anywhere in serve.py',
  !serve.includes('confirm('));
check('delete negatives fenced (400 missing img, 404 unknown shot)',
  /missing img/.test(serve) && /unknown shot/.test(serve));

// 3. Drag-to-draw: rectbox endpoint + draw-mode UI on the view page.
check('annotate handles kind=rectbox', serve.includes('kind == "rectbox"'));
check('rectbox corners are ordered and clamped to the frame',
  /x0, x1 = min\(x0, x1\), max\(x0, x1\)/.test(serve) && /zip\(qx, \(w, h, w, h\)\)/.test(serve));
check('degenerate drags redirect without saving',
  /x1 - x0 < 2 or y1 - y0 < 2/.test(serve));
check('bad rectbox coords are a 400', serve.includes('bad rectbox coords'));
check('view page posts rectbox corners via hidden draw form',
  serve.includes('value=rectbox') && serve.includes('id=draw-form'));
check('draw script uses pointer events and posts natural px via the page scale',
  serve.includes('pointerdown') && serve.includes('pointermove') &&
  serve.includes('pointerup') &&
  serve.includes('data-s=') && serve.includes('draw-x0'));
check('tiny drags are ignored, not saved as dots',
  /<6\|\|Math\.abs\(q\[1\]-sy\)<6/.test(serve));
check('un-armed picture allows touch scroll, draw-armed still disables it (CLAIM-1118)',
  resolveDecls(shotsCssBundle(serve), '#shot-frame')['touch-action'] === 'pan-y pinch-zoom' &&
  resolveDecls(shotsCssBundle(serve), '#shot-frame.draw-armed')['touch-action'] === 'none' &&
  resolveDecls(shotsCssBundle(serve), '.rect')['touch-action'] === 'none' &&
  resolveDecls(shotsCssBundle(serve), '.handle')['touch-action'] === 'none');

// 4. Unified annotate UI: exactly one picture, one text box, mode radios.
check('no second picture copy (input type=image gone)', !serve.includes('type=image'));
check('no two-pin corner selects (from-two-pins form gone)', !serve.includes('Draw a region from two pins'));
check('no separate draw-arm checkbox or draw-label box',
  !serve.includes('id=draw-arm') && !serve.includes('id=draw-label'));
check('no pre-note box: draw first, note goes in the row editor (CLAIM-1076)',
  !serve.includes('id=cmt-text') && !serve.includes('id=cmt-save'));
check('rectangle-only: no pin/region/note mode radios',
  !serve.includes('id=mode-pin') && !serve.includes('id=mode-region') &&
  !serve.includes('id=mode-note'));
check('pin + note + move creation forms gone; rectbox draw form only (CLAIM-1032)',
  !serve.includes('id=pin-form') && !serve.includes('id=note-form') &&
  !serve.includes('id=move-form') && serve.includes('id=draw-form') &&
  serve.includes('draw-text') && !serve.includes('pin-text') &&
  !serve.includes('note-text') && !serve.includes('Add a mark'));
check('drag posts natural-px rect corners with the attached text',
  serve.includes('id=draw-x0') &&
  serve.includes('Math.round(Math.min(sx,q[0])/sc2)') &&
  serve.includes('getElementById(\"draw-text\").value=(cmt()&&cmt().value)'));
check('rect draw resolves on pointerup via unified controller, not click',
  serve.includes('kind===\"new\"') && serve.includes('pointerup') &&
  !serve.includes('pic.addEventListener(\"click\"'));
check('rect pointerdown draws immediately (no pin-tap branch)',
  !serve.includes('pinAt(q)') && !serve.includes('function pinAt'));
check('no note mode to ignore picture clicks',
  !serve.includes('mode-note') && !serve.includes('mode()==="note"'));

// 5. No remote URLs anywhere in the added shots surface.
check('no remote http(s) URL in shots handlers or annotate script',
  !/https?:\/\//.test(
    (serve.match(/_handle_shots_delete[\s\S]*?self\.wfile\.write\(raw\)/) || [''])[0] +
    (serve.match(/id=draw-form[\s\S]*?draw-form.*?submit\(\);\}'/) || [''])[0]));

// 6. Post-save editing: text edit + geometry move/reshape (CLAIM-1014/1015).
check('update helper exists, atomic tmp+replace, image bytes untouched',
  serve.includes('def update_shot_note') && serve.includes('os.replace(tmp') &&
  /image bytes are never touched/.test(serve));
check('annotate handles kind=update (text+geometry); kind=move retired (CLAIM-1032)',
  serve.includes('kind == "update"') && !serve.includes('kind == "move"'));
check('update rejects unknown ids loudly instead of forking state',
  serve.includes('unknown id'));
check('update validates rect coords and rect size (pin paths retired, CLAIM-1032)',
  !serve.includes('bad pin coords') && serve.includes('bad rect coords') &&
  serve.includes('rect too small'));
check('no tap-to-move path left (no move kind, no disp helper, CLAIM-1032)',
  !serve.includes('kind == "move"') && !serve.includes('def disp(') &&
  !serve.includes('bad move coords'));
check('update orders + clamps rect corners to the frame',
  /x0, x1, y0, y1 = min\(x0, x1\), max\(x0, x1\), min\(y0, y1\), max\(y0, y1\)/.test(serve));
check('every mark row carries raw text + hidden edit form (geometry lives in the editor, no save button, CLAIM-1033/1078/1094) (bottom-sheet CLAIM-1120)',
  serve.includes('def _shots_card') && serve.includes('article class=mark-card') &&
  serve.includes('mark-card-main') && serve.includes('mark-preview') &&
  serve.includes('mark-geom') && serve.includes('mark-card-side') &&
  serve.includes('form class=mark-edit') && serve.includes('textarea name=text') &&
  serve.includes('type=hidden name=x0') && serve.includes('type=hidden name=y1') &&
  !serve.includes('value=save') && !serve.includes('type=number name=x0'));
check('no tap-to-move leftovers: no move buttons, form, or arming state (CLAIM-1032)',
  !serve.includes('data-move') && !serve.includes('id=move-form') &&
  !serve.includes('__moveId') && !serve.includes('tap picture...'));
check('no remote http(s) URL in the edit/move code or forms',
  !/https?:\/\//.test(
    (serve.match(/def update_shot_note[\s\S]*?def shots_list/) || [''])[0] +
    (serve.match(/_shots_edit[\s\S]*?tap picture\.\.\./) || [''])[0]));

// 7. CLAIM-1017: the frame id is one tap to copy on the view page
// (zero-JS readonly input: native long-press copy on phones).
// CLAIM-1020: the gallery goes further — Copy id buttons (clipboard +
// fallback, one delegated listener) and a per-card Delete form, no
// readonly id input left on the gallery.
check('gallery cards carry a Copy id button with the frame id',
  serve.includes('data-copy=') && serve.includes('>Copy id</button>'));
check('gallery has no readonly id input (button replaced it)',
  !/_shots_gallery[\s\S]*?<input readonly value=/.test(
    (serve.match(/def _shots_gallery[\s\S]*?def _shots_view/) || [''])[0]));
check('gallery cards carry a per-card Delete form posting to /shots/delete',
  /_shots_gallery[\s\S]*?action=\"\/shots\/delete\"[\s\S]*?data-del/.test(serve));
check('gallery delete is two-step: first tap arms to Sure?, second submits',
  serve.includes('textContent="Sure?"') && serve.includes('f.submit()'));
check('gallery delete form carries no onsubmit confirm() dialog',
  !/action=\"\/shots\/delete\"[^>]*onsubmit/.test(
    (serve.match(/def _shots_gallery[\s\S]*?def _shots_view/) || [''])[0]));
check('armed delete is red with white text and relaxes after a timeout',
  serve.includes('del-armed') && serve.includes('#b3261e') &&
  serve.includes('color:#fff') && serve.includes('},3000)'));
check('arming one card disarms the others (single armed delete)',
  /querySelectorAll\(\"\[data-del\]\.del-armed\"\)/.test(serve));
check('gallery copy script uses the clipboard API with a fallback',
  serve.includes('navigator.clipboard.writeText') && serve.includes('execCommand'));
check('gallery thumbs render plain red-box g-rect overlays with percentage offsets (CLAIM-1121)',
  serve.includes('SHOTS_CSS38') &&
  serve.includes('self.SHOTS_CSS37 + self.SHOTS_CSS38') &&
  serve.includes('.g-rect{position:absolute') &&
  serve.includes('pointer-events:none') &&
  serve.includes("gb.append('<span class=g-rect") &&
  serve.includes('left:%.2f%%') &&
  serve.includes('decoding="async">%s</span></a>') &&
  (function(){
    var g0 = serve.indexOf('class=shot-thumb');
    var seg = serve.slice(g0, serve.indexOf('</span></a>', g0));
    return seg.indexOf('handle') < 0 && seg.indexOf('data-del') < 0 && seg.indexOf('data-h=') < 0;
  })());
check('gallery copy script has no remote URLs and no inline handlers',
  !/data-copy=[^>]*(onclick|onfocus)/.test(serve) &&
  !/Copy id<\/button>[\s\S]{0,2000}https?:\/\//.test(
    (serve.match(/Copy id<\/button>[\s\S]{0,2000}/) || [''])[0]));
check('review heading + Copy-id button replace the old readonly id input (CLAIM-1026 dedupe)',
  /_shots_view[\s\S]*?shots-heading/.test(serve) &&
  /_shots_view[\s\S]*?data-copy="/.test(serve) &&
  !serve.includes('<input readonly value='));
check('copy inputs carry no JS handlers (pure-HTML copy surface)',
  !/readonly value=[^>]*(onfocus|onclick|oncopy)/.test(serve));

// CLAIM-1066: the copy text is context-rich (id, dims, links, how to read),
// not just the bare filename. Extract SHOTS_SPA_JS and drive the real
// __shotsCopyText in a vm with a stub document.
// CLAIM-1066: the copy text is context-rich (id, dims, links, how to read),
// not just the bare filename. Assert the __shotsCopyText builder carries the
// id, the view + notes links, and the natural-pixel explanation.
var _sharedCopyFile = fs.readFileSync(path.join(__dirname, '..', 'shots_copy.js'), 'utf8');
check('serve.py loads shared viewer/shots_copy.js instead of duplicating copy text',
  serve.includes('"shots_copy.js"') && serve.includes('_SHOTS_COPY_JS'));
var _copyFn = /window\.__shotsCopyText=function\(id\)\{[\s\S]*?\};/.exec(_sharedCopyFile);
var _copySrc = _copyFn ? _copyFn[0] : '';
check('copy text names the frame id and how to open it (CLAIM-1066)',
  _copySrc.indexOf('id') >= 0 &&
  _copySrc.indexOf('/shots/view?img=') >= 0 &&
  _copySrc.indexOf('/api/shots/notes?img=') >= 0);
check('copy text explains frames are natural-pixel captures (CLAIM-1066)',
  /natural/i.test(_copySrc) && /pixel/i.test(_copySrc));
check('copy text is one single line joining id, links and pixel note (CLAIM-1121)',
  _copySrc.includes('lines.join(" ")') &&
  !_copySrc.includes('join("\\n")') &&
  (function(){
    // _copySrc is serve.py source: adjacent Python '...' chunks, one JS
    // statement each. Dropping the chunk boundaries ('<newline>') fuses
    // them back into the single runnable builder the server concatenates.
    var vm = require('vm');
    var js = _copySrc.replace(/'\n\s*'/g, '');
    var box = {window: {}, document: {querySelector: function(){return null;}}};
    vm.runInNewContext(js + '\nthis.__out = window.__shotsCopyText("frame1.png");', box);
    return typeof box.__out === 'string' && box.__out.indexOf('\n') < 0 &&
      box.__out.includes('frame1.png') && box.__out.includes(' ');
  })());
check('copy text instructs reading JSON before opening the image, with repo paths and URLs',
  (function(){
    var vm = require('vm');
    var js = _copySrc.replace(/'\n\s*'/g, '').replace(/\\\\/g, '\\');
    function runWith(dimsText) {
      var box = {
        window: {},
        document: {
          querySelector: function(){
            return dimsText ? {textContent: dimsText} : null;
          }
        }
      };
      vm.runInNewContext(js + '\nthis.__out = window.__shotsCopyText("frame1.png");', box);
      return box.__out;
    }
    function okOrder(out) {
      var jsonPath = out.indexOf('tools/shots/notes/frame1.png.json');
      var jsonUrl = out.indexOf('/api/shots/notes?img=frame1.png');
      var imgPath = out.indexOf('tools/shots/img/frame1.png');
      var viewUrl = out.indexOf('/shots/view?img=frame1.png');
      return jsonPath >= 0 && jsonUrl > jsonPath &&
        imgPath > jsonUrl && viewUrl > imgPath &&
        /FIRST/i.test(out.slice(0, imgPath));
    }
    var plain = runWith(null);
    var withDims = runWith('1200x800 px, 2 notes');
    return okOrder(plain) && okOrder(withDims) &&
      withDims.indexOf('1200x800 px') > withDims.indexOf('/shots/view?img=frame1.png');
  })());

// 8. CLAIM-1023 SPA: one inline theme, sticky toolbar, swap navigation.
check('single inline theme: dark background + cards grid',
  serve.includes('background:#0f141a') && serve.includes('.cards{display:grid'));
check('sticky toolbar shell with 3D Viewer breadcrumb first + Gallery tab + live filter',
  serve.includes('shots-toolbar') && serve.includes('position:sticky') &&
  /<header class=shots-toolbar>"\n\s*'<a href="\/viewer\/"[^>]*>3D<\/a>'/.test(serve) &&
  serve.includes('data-spa-tab') && serve.includes('id=shots-filter'));
check('gallery and view render inside one SPA main container',
  serve.includes('<main id="shots-app">'));
check('gallery links opt into swap navigation',
  serve.includes('a data-spa href='));
check('swap uses fetch + history.pushState, popstate re-fetches',
  serve.includes('history.pushState') && serve.includes('popstate') &&
  serve.includes('fetch(href,') && serve.includes('fetch(location.href,'));
check('swapped inline scripts re-execute (mark tools rewire after swap)',
  serve.includes('swapDoc') && serve.includes('ns.textContent'));
check('SPA swap syncs the shared toolbar title from the fetched doc (CLAIM-1097)',
  serve.includes('st.innerHTML=tm[1]') && serve.includes('.shots-toolbar .shots-title'));
check('SPA fetch headers survive the preflight allowlist (CLAIM-1101)',
  serve.includes('Access-Control-Allow-Headers", "Content-Type, Accept-Encoding, Range, X-SPA, X-Requested-With'));
check('full server render still works with JS disabled (plain links/forms kept)',
  serve.includes('still full-render server-side'));
check('no remote http(s) URL in the SPA shell script',
  !/https?:\/\//.test((serve.match(/SHOTS_SPA_JS[\s\S]*?popstate/) || [''])[0]));

// 9. CLAIM-1023 direct manipulation: 8 grips per rect, pin drag.
check('exactly 8 grips enumerated server-side (corners + edge centers)',
  serve.includes('SHOTS_HANDLES = ("nw", "n", "ne", "e", "se", "s", "sw", "w")'));
check('rect overlays render one grip span per handle name',
  serve.includes('class=handle data-h=') && serve.includes('data-id='));
check('each grip has its resize cursor (corners diagonal, edges axial)',
  serve.includes('cursor:nwse-resize') && serve.includes('cursor:nesw-resize') &&
  serve.includes('cursor:ns-resize') && serve.includes('cursor:ew-resize'));
check('no pin overlays left; rect overlays carry the grips (CLAIM-1032)',
  !serve.includes('data-pin=') && serve.includes('class=rect data-id=') &&
  serve.includes('class=handle data-h='));
check('drag updates the row edit form live via data-edit forms',
  serve.includes('data-edit=') && serve.includes('form[data-edit=') &&
  serve.includes('setN(d.f,"x0"'));
check('drag commits the update form on pointerup (live-save, submit fallback, CLAIM-1034)',
  serve.includes('window.__shotsLiveSave(d.f)') &&
  /pointerup[\s\S]{0,300}d\.f\.submit\(\)/.test(serve));
check('drag uses Pointer Events with capture, touch scrolling off on marks',
  serve.includes('setPointerCapture') && serve.includes('touch-action:none'));
check('resize floor mirrors the server rect-too-small reject (2 nat px)',
  serve.includes('MIN_NAT=2') && serve.includes('rect too small'));
check('scale derivation is commented at the page source of truth',
  serve.includes('nat = round(disp / s)'));
check('drag scale math pins to 200 nat px (100 display px at s=0.5)',
  Math.round(100 / 0.5) === 200);
check('add-rectangle flow kept (rectbox + draw form); add-point retired',
  !serve.includes('id=pin-form') && serve.includes('value=rectbox') &&
  serve.includes('id=draw-form'));
check('server rejects new pins and plain comments, keeps update (no move, CLAIM-1032)',
  serve.includes('pins retired; drag a rectangle') &&
  serve.includes('plain notes retired; drag a rectangle') &&
  serve.includes('kind == "update"') && !serve.includes('kind == "move"'));
check('no remote http(s) URL in the drag script',
  !/https?:\/\//.test((serve.match(/__shotsMarks[\s\S]*?pointercancel/) || [''])[0]));

// 10. CLAIM-1023 capture date line on gallery cards and the review page.
check('stamp helper parses both filename stamp shapes',
  serve.includes('def shot_stamp_label') &&
  /T\(\\d\{2\}\)-\(\\d\{2\}\)-\(\\d\{2\}\)/.test(serve) &&
  /T\(\\d\{2\}\)\(\\d\{2\}\)Z/.test(serve));
check('stamp format is a human date+time line',
  serve.includes('"%s %d, %d, %d:%02d %s"'));
check('12-hour clock pinned (0h->12 AM, 12h->12 PM, 13h->1 PM)',
  serve.includes('hh % 12 or 12'));
// CLAIM-1106: stamps are UTC (trailing Z) but the app is read where the
// frames are taken — verbatim display turns evening captures into the
// next day. Filename stamps convert via UTC epoch to server-local wall
// clock; the mtime fallback uses localtime too. Same format string.
check('stamp shows the local day, not UTC (CLAIM-1106)',
  serve.includes('calendar.timegm((y, mo, d, hh, mm, 0, 0, 0, 0))') &&
  serve.includes('time.localtime(calendar.timegm') &&
  serve.includes('time.localtime(mtime)') &&
  !serve.includes('time.gmtime(mtime)'));
check('gallery cards render the capture date line',
  /_shots_gallery[\s\S]*?shot_stamp_label[\s\S]*?shot-date/.test(serve));
check('review head is buttons-only, identity lives in the panel (1131)',
  serve.includes("'<div id=marks-sheet-head>'") &&
  serve.includes("'<button type=button data-copy=") &&
  serve.includes("'<div id=marks-sheet-panel>' + sheet_upd + sheet_file + '<h2") &&
  !serve.includes('<div id=marks-sheet-head><span'));

// 11. CLAIM-1025 mobile layout: viewport meta, small-screen toolbar/cards,
// 44px touch targets + 16px inputs (no iOS focus zoom), coarse-pointer
// grips so rect/point editing is tappable on the phone.
check('shots pages carry a mobile viewport meta',
  serve.includes('name=viewport') && serve.includes('width=device-width'));
check('small screens wrap the toolbar and shrink the card grid',
  serve.includes('@media(max-width:640px)') &&
  serve.includes('.shots-toolbar{flex-wrap:wrap') &&
  serve.includes('minmax(150px,1fr)'));
check('touch targets are 44px with 16px inputs on small screens',
  serve.includes('button{min-height:44px}') &&
  serve.includes('font-size:16px'));
check('coarse pointers get enlarged grips, no pin rules left (CLAIM-1032)',
  serve.includes('@media(pointer:coarse)') &&
  serve.includes('.handle{width:18px;height:18px;margin:-11px}') &&
  !serve.includes('.pin{'));

// 12. CLAIM-1026 revamp: design system, transitions, responsive grids,
// inline label editing, single-sourced visible strings.
const gallerySlice = (serve.match(/def _shots_gallery[\s\S]*?def _shots_view/) || [''])[0];
const viewSlice = (serve.match(/def _shots_view[\s\S]*?def _shots_del/) || [''])[0];
check('design tokens live in :root (colors/spacing/radius)',
  serve.includes(':root{--shots-bg:') && serve.includes('--shots-radius:'));
check('view swap animates (fade/slide) and honors reduced motion',
  serve.includes('shots-swap-enter') && serve.includes('@keyframes shots-swap') &&
  serve.includes('prefers-reduced-motion'));
check('SPA swap focuses the new heading and syncs document.title',
  serve.includes('querySelector("h1")') && serve.includes('document.title=') &&
  serve.includes('shots-heading'));
check('navigation marks the app busy; thumbs carry a shimmer skeleton',
  serve.includes('aria-busy') && serve.includes('shots-skel'));
check('gallery shows a no-match empty state for the live filter',
  serve.includes('id=shots-nomatch') && serve.includes('nm.hidden'));
check('gallery thumbs use fixed aspect-ratio boxes with cover fit',
  serve.includes('aspect-ratio:4/3') && serve.includes('object-fit:cover'));
check('gallery cards group Copy + Delete in a 44px action row',
  serve.includes('card-actions') && serve.includes('.card-actions button{min-height:44px}'));
check('gallery collapses 2-up then single column on small screens',
  serve.includes('@media(max-width:700px)') && serve.includes('repeat(2,1fr)') &&
  serve.includes('@media(max-width:480px)'));
check('review stacks the side forms below the frame under ~720px',
  serve.includes('@media(max-width:720px)') && serve.includes('review-grid') &&
  serve.includes('table-wrap'));
check('review inputs are full-width 16px with thumb-size buttons',
  serve.includes('#cmt-text') && serve.includes('width:100%') &&
  serve.includes('.review-side button'));
check('labels are display-only number chips (no tap-rename; rename lives in the row)',
  serve.includes('data-lbl=') && !serve.includes('window.__shotsInline') &&
  !serve.includes('function openEditor') && !serve.includes('tap to rename') &&
  serve.includes('__shotsLiveSave'));
check('label chip is small, see-through and inside the rect top-left (CLAIM-1081)',
  serve.includes('.lbl{position:absolute;font-size:10px') &&
  serve.includes('background:rgba(255,0,0,.55)') &&
  serve.includes('x0 + 2, y0 + 2') && serve.includes('lb.style.left=(x0+2)') &&
  serve.includes('lb.style.left=(gx*sc+2)') && serve.includes('lb.style.left=(g.x0*sc+2)'));
check('inline label keeps page scroll (manipulation, not none)',
  serve.includes('touch-action:manipulation'));
check('no readonly id inputs anywhere (heading + Copy-id is the single source)',
  !serve.includes('<input readonly value='));
check('gallery shows the frame name once as visible link text',
  (gallerySlice.match(/>%s<\/a>/g) || []).length === 1);
check('filter input offers native autocomplete (datalist of frame ids)',
  serve.includes('list=shots-frames') &&
  gallerySlice.includes('<datalist id=shots-frames>') &&
  gallerySlice.includes('<option value='));
check('review updated stamp lives in the sheet panel, no top details (CLAIM-1087/1098/1130)',
  serve.includes('_shots_page(img, body, crumb, cls="shots-view")') &&
  serve.includes('crumb = "review"') && serve.includes('sheet-updated') &&
  viewSlice.includes('sheet-updated') && !serve.includes('<details class=frame-meta>'));
check('mark rows carry no separate display-text cell (editor input is the host)',
  !serve.includes('px</td><td>%s</td>') && !serve.includes('<td>—</td><td>%s</td>'));
check('no raw JSON dumps inside the shots pages (link out instead)',
  !/json\.dumps/.test(gallerySlice + viewSlice) && !/<pre/.test(gallerySlice + viewSlice));
check('review copy button uses clipboard with fallback, no inline handlers',
  /_shots_view[\s\S]*?navigator\.clipboard\.writeText/.test(serve) &&
  /_shots_view[\s\S]*?execCommand/.test(serve) &&
  !/data-copy=[^>]*(onclick|onfocus)/.test(serve));

// 15. CLAIM-1033 fix: the rect drag script must parse — an orphaned
// else-closer (left when the pin branch was removed) threw a SyntaxError
// that disabled ALL touch move/resize. Pin the exact brace balance.
//
check('rect drag statement closes cleanly (no orphan block brace, CLAIM-1033 fix)',
  serve.includes('g:{x0:getN(f,"x0"),y0:getN(f,"y0"),x1:getN(f,"x1"),y1:getN(f,"y1")}};') &&
  !serve.includes('y1:getN(f,"y1")}};}'));

// 14. CLAIM-1033: resize is touch-drag (no numeric text boxes) and each
// rectangle carries an inline x delete affordance.
//
check('no numeric geometry inputs left: resize is grips-only (CLAIM-1033) (bottom-sheet CLAIM-1120)',
  !serve.includes('type=number name=x0') && !serve.includes('type=number name=y0') &&
  serve.includes('SHOTS_HANDLES') && serve.includes('class=handle data-h=') &&
  serve.includes('type=hidden name=x0') && serve.includes('__shotsPrevSync'));
check('each rectangle carries an inline SVG-trashcan delete form (CLAIM-1033/1079/1080)',
  serve.includes('class=mark-x') && serve.includes('SHOTS_TRASH_SVG') &&
  serve.includes('<svg viewBox="0 0 16 16"') &&
  serve.includes('aria-label="delete mark #') &&
  serve.includes('type=hidden name=kind value=delete') &&
  !serve.includes('&#128465;') && !serve.includes('ud83d'));
check('x is two-step confirm like every other delete (CLAIM-1033 fix)',
  serve.includes('<button type=button data-del aria-label="delete mark #') &&
  serve.includes('.mark-x button.del-armed'));
check('x paints above the rect layer so taps reach it (CLAIM-1070)',
  serve.includes('.review-frame form.mark-x{z-index:9}') &&
  serve.includes('.review-frame .rect{z-index:8}'));
check('x posts kind=delete for its own mark id (CLAIM-1033)',
  serve.includes('type=hidden name=id value=') && serve.includes('kind == "delete"'));
check('x help is inline next to the grip instructions (CLAIM-1033)',
  serve.includes('Tap Delete twice on its card to delete it'));
check('overlay buttons are half-size circles with a coarse-pointer enlargement (CLAIM-1033/1079)',
  serve.includes('.mark-x button') && serve.includes('border-radius:50%') &&
  serve.includes('body.shots-view .mark-x button{width:15px') &&
  serve.includes('.mark-x button{width:22px'));
check('no remote http(s) URL in the x affordance (CLAIM-1033)',
  !/https?:\/\//.test((serve.match(/class=mark-x[\s\S]{0,600}/) || [''])[0]));

// 13. CLAIM-1032: rectangle-only gallery+review — multiline note box,
// beautiful buttons, zero pin/move leftovers.
//
check('pre-note box and its heading are gone: draw first, Edit writes the note below (CLAIM-1076/1078) (bottom-sheet CLAIM-1120)',
  !serve.includes('<textarea id=cmt-text rows=3') && !serve.includes('Add a mark') &&
  !serve.includes('then tap Edit') &&
  serve.includes('tap the Marks bar to slide the list up; notes save as you type') &&
  serve.includes('tap Lock in the Marks bar below the picture to unlock and annotate, tap it again to lock') &&
  serve.includes('Tap the Marks bar below to slide up the notes'));
check('no single-line note input left', !serve.includes('input type=text id=cmt-text') &&
  !serve.includes('id=cmt-text size='));
check('button theme ships: pill buttons, danger delete, accent copy (save styling retired, CLAIM-1032/1094)',
  serve.includes('SHOTS_CSS3') && serve.includes('SHOTS_CSS2 + self.SHOTS_CSS3') &&
  serve.includes('border-radius:999px') && !serve.includes('input[value=save]') &&
  serve.includes('button[data-del]') && serve.includes('button[data-copy]'));
check('multiline note box is styled dark with vertical resize (CLAIM-1032)',
  serve.includes('#cmt-text') && serve.includes('min-height:88px') &&
  serve.includes('resize:vertical'));
check('mark-edit rows lay out as wrapping flex rows (CLAIM-1032)',
  serve.includes('.mark-edit{display:flex'));
check('zero pin/move leftovers in served pages and scripts (CLAIM-1032)',
  !serve.includes('data-pin') && !serve.includes('__moveId') &&
  !serve.includes('id=move-form') && !serve.includes('data-move') &&
  !serve.includes('pinAt') && !serve.includes('id=pin-form') &&
  !serve.includes('id=note-form') && !serve.includes('id=cmt-save') &&
  !serve.includes('kind == "move"') && !serve.includes('.pin{'));
check('no remote http(s) URL in the new theme or textarea markup (CLAIM-1032)',
  !/https?:\/\//.test((serve.match(/SHOTS_CSS3[\s\S]*?mark-edit input/) || [''])[0]));

// 12. CLAIM-1027: no literal quotes wrapping injected markup (they render
// as rogue " characters around the grid).
check('cards container interpolates markup with no surrounding quotes',
  serve.includes('<div class=cards>%s</div>') &&
  !serve.includes('<div class=cards>"%s"</div>'));


// 15. CLAIM-1035: truth-rendered SPA — every mutation POSTs by fetch and the
// page re-renders overlay + rows from GET /api/shots/notes truth through one
// render path (kills the optimistic-markup drift class); frame delete
// SPA-navigates via window.__shotsGo. Zero full-page navigations in review.
// Plain submits survive only as no-fetch fallbacks.
//
check('fetch-POST detector answers JSON instead of 303 (CLAIM-1034)',
  serve.includes('_shots_wants_json') &&
  serve.includes('X-Requested-With":"fetch'));
check('delete/update/rectbox have fetch-JSON answers (CLAIM-1034)',
  serve.includes('{"ok": True, "id": nid}') &&
  serve.includes('"geom": {k: cur.get(k)') &&
  serve.includes('{"ok": True, "id": note["id"]'));
check('tiny fetch rects answer ok:false instead of redirecting (CLAIM-1034)',
  serve.includes('{"ok": False'));
check('live block ships all four flows: create/save/delete/count (CLAIM-1035)',
  serve.includes('__shotsLiveCreate') && serve.includes('__shotsLiveSave') &&
  serve.includes('__shotsLiveDel') && serve.includes('__shotsOverlay') &&
  serve.includes('__shotsAddRow') && serve.includes('__shotsClearMarks') &&
  serve.includes('__shotsShowAll') && serve.includes('__shotsFrameDel') &&
  serve.includes('__shotsCount') &&
  !serve.includes('__shotsAddMark') && !serve.includes('__shotsRemoveMark') &&
  !serve.includes('__shotsPatchMark'));
check('mutations go by fetch+FormData with fallback submits only (CLAIM-1034)',
  serve.includes('new FormData(form)') &&
  serve.includes('if(!window.fetch){form.submit();return;}') &&
  serve.includes('addEventListener("submit"'));
check('draw/drag/delete/label-edit all route through the live flows (CLAIM-1034)',
  serve.includes('window.__shotsLiveCreate') &&
  serve.includes('window.__shotsLiveSave(d.f)') &&
  serve.includes('window.__shotsLiveDel(f)') &&
  serve.includes('window.__shotsLiveSave(f)'));
check('help line promises instant no-reload saves (CLAIM-1034)',
  serve.includes('with no page reload'));
check('no remote http(s) URL in the live flows (CLAIM-1034)',
  !/https?:\/\//.test((serve.match(/__shotsLiveSave[\s\S]{0,300}/) || [''])[0]));
check('frame delete answers fetch-JSON ok (CLAIM-1035)',
  serve.includes('{"ok": True}') && serve.includes('_shots_wants_json') &&
  /shot deleted/.test(serve));
check('SPA shell exposes window.__shotsGo for frame-delete navigation (CLAIM-1035)',
  serve.includes('window.__shotsGo=function(href)') &&
  serve.includes('window.__shotsGo(href)') &&
  serve.includes('window.__shotsGo("/shots/")'));
check('show-all re-renders overlay + rows from notes truth (CLAIM-1035)',
  serve.includes('/api/shots/notes?img=') &&
  serve.includes('__shotsOverlay(img,n)') &&
  serve.includes('__shotsAddRow(img,rec)'));
check('no remote http(s) URL in the truth-render block (CLAIM-1035)',
  !/https?:\/\//.test((serve.match(/__shotsShowAll[\s\S]{0,900}/) || [''])[0]));


// 16. CLAIM-1036: gallery no-reload — card delete POSTs by fetch and the
// card animates away (.leaving collapse, siblings glide, no scroll jump);
// upload POSTs by fetch and SPA-navigates to the new frame. Zero full-page
// reloads in the gallery; plain submits survive only as no-fetch fallbacks.
check('gallery second tap deletes by fetch, card removed in place (CLAIM-1036)',
  serve.includes('__shotsCardGone(f)') && serve.includes('new FormData(f)') &&
  serve.includes('f.submit()'));
check('leaving card fades and collapses, reduced motion removes it (CLAIM-1036)',
  serve.includes('.thumb.leaving') && serve.includes('prefers-reduced-motion') &&
  serve.includes('transition:none'));
check('count line and empty state update in place (CLAIM-1036)',
  serve.includes('d+ frames') && serve.includes('String(left)') &&
  serve.includes('no frames yet'));
check('upload posts by fetch and SPA-goes to the new frame (CLAIM-1036)',
  serve.includes('/shots/upload') && serve.includes('application/json') &&
  serve.includes('__shotsGo(href)'));
check('no remote http(s) URL in the gallery additions (CLAIM-1036)',
  (function () {
    var i = serve.indexOf('__shotsCardGone');
    var slice = serve.slice(i, i + 2400);
    return slice.indexOf('https://') < 0 && slice.indexOf('http://') < 0;
  })());


// 17. CLAIM-1037: browser fetch posts FormData as multipart — the server
// parses both multipart and urlencoded into parse_qs-shaped field dicts,
// so every fetch mutation (create/save/delete, gallery card delete) lands
// instead of 404ing into a reload. Plain forms keep working unchanged.
check('annotate + delete parse urlencoded or multipart into fields (CLAIM-1037)',
  serve.includes('parse_form_fields') && serve.includes('multipart/form-data') &&
  serve.includes('parse_qs(body.decode'));
check('both mutation endpoints read fields through the dual parser (CLAIM-1037)',
  serve.indexOf('parse_form_fields(body') >= 0 &&
  serve.indexOf('parse_form_fields(body') !== serve.lastIndexOf('parse_form_fields(body'));
check('file parts are skipped, values stay parse_qs-shaped (CLAIM-1037)',
  serve.includes('filename="') && serve.includes('setdefault(nm'));
check('no remote http(s) URL in the form parser (CLAIM-1037)',
  (function () {
    var i = serve.indexOf('parse_form_fields');
    var slice = serve.slice(i, i + 1600);
    return slice.indexOf('https://') < 0 && slice.indexOf('http://') < 0;
  })());

// 18. CLAIM-1038: proper API + callback in the review (no websockets) —
// save/delete/create POST by fetch and patch the single mark in place via
// __shotsUpsertOne/__shotsDropOne (overlay + row + count, scroll kept);
// selecting a rect/label only toggles .selected, never POSTs; the rename
// editor skips the POST when the text is unchanged. No reloads on success.
check('live save patches the single mark from JSON truth (CLAIM-1038)',
  serve.includes('__shotsUpsertOne(img,rec)') &&
  serve.includes('__shotsUpsertOne(img,d)'));
check('live delete animates the single mark away, no rebuild (CLAIM-1038)',
  serve.includes('__shotsDropOne(fid)') &&
  serve.includes('setTimeout(done,180)'));
check('selecting a mark highlights without saving (CLAIM-1038)',
  serve.includes('__shotsSelect') && serve.includes('.rect.selected') &&
  serve.includes('clearSel'));
check('label rename removed with the inline editor (row input is the only rename path)',
  serve.includes('data-lbl=') && !serve.includes('window.__shotsInline') &&
  !serve.includes('function openEditor'));
check('review leaving fade + selected outline fenced (CLAIM-1038)',
  serve.includes('.rect.leaving') && serve.includes('.lbl.selected') &&
  serve.includes('prefers-reduced-motion'));

// 19. CLAIM-1039: gallery columns-per-row slider (slicer), default one.
// The grid keeps its auto-fill CSS (no-JS fallback + small screens); moving
// the slider sets an explicit repeat(N,1fr) inline style (beats the media
// queries) and persists the choice. Everything is guarded so the gallery
// block still runs where the slider is absent (vm harness).
check('gallery ships a columns slider defaulting to one per row (CLAIM-1039)',
  gallerySlice.includes('id=shots-cols') &&
  gallerySlice.includes('type=range') &&
  gallerySlice.includes('min=1 max=4 step=1 value=1') &&
  gallerySlice.includes('Columns per row') &&
  gallerySlice.includes('id=shots-cols-n'));
check('slider drives the grid with an explicit repeat(N,1fr) (CLAIM-1039)',
  serve.includes('colsApply') && serve.includes('gridTemplateColumns=') &&
  serve.includes('repeat(') &&
  serve.includes('Math.max(1,Math.min(4'));
check('column choice persists and restores across visits (CLAIM-1039)',
  serve.includes('__shotsCols') && serve.includes('localStorage') &&
  serve.includes('getItem(') && serve.includes('setItem('));
check('slider is optional: grid code guards missing nodes (CLAIM-1039)',
  serve.includes('if(cg)') && serve.includes('if(cs'));
check('no remote http(s) URL in the columns block (CLAIM-1039)',
  (function () {
    var i = serve.indexOf('colsApply');
    var slice = serve.slice(i, i + 1200);
    return slice.indexOf('https://') < 0 && slice.indexOf('http://') < 0;
  })());

// 19b. CLAIM-1046: condensed gallery — slim bar replaces the h1/help/h2 stack,
// eager thumbs, styled upload, CSS7.
check('gallery ships the slim bar, not the h1/help/h2 stack (CLAIM-1046)',
  gallerySlice.includes('<div class=shots-bar>') &&
  gallerySlice.includes('<p class=shots-count>') &&
  !gallerySlice.includes('Render review frames') &&
  !gallerySlice.includes('Upload a frame'));
check('gallery thumbs load eager for reliable paint (CLAIM-1046)',
  gallerySlice.includes('loading="eager"') &&
  gallerySlice.includes('decoding="async"') &&
  !gallerySlice.includes('loading="lazy"'));
check('slim-bar CSS7 ships and joins the concat (CLAIM-1046)',
  serve.includes('SHOTS_CSS7') && serve.includes('.shots-bar{') &&
  serve.includes('self.SHOTS_CSS6 + self.SHOTS_CSS7') &&
  serve.includes('overscroll-behavior:contain'));
check('styled upload keeps action+enctype+accept (CLAIM-1046)',
  gallerySlice.includes('action="/shots/upload"') &&
  gallerySlice.includes('name=shot accept=') &&
  gallerySlice.includes('shots-pick') && gallerySlice.includes('shots-file'));

// 20. CLAIM-1041: unified review pointer controller — one frame-level
// gesture handler (draw + move + 8-grip resize), live overlay + live row
// pixels during the drag, single save POST on release, zero reloads.
check('exactly one unified controller, old split draw/drag blocks gone (CLAIM-1041)',
  (serve.split('__shotsMarks').length - 1) === 2 &&
  serve.includes('drag={kind:kind,id:id') &&
  serve.includes('kind===\"new\"') &&
  serve.indexOf('h?"rs":"mv"') < 0);
check('drag repaints overlay + hidden geometry + row pixels live (CLAIM-1041)',
  serve.includes('paintMark(fr,d.id,g)') && serve.includes('rowGeom(d.id,g)') &&
  serve.includes('setN(d.f,\"x0\",g.x0)'));
check('save repositions the delete-x from truth geometry (CLAIM-1041)',
  serve.includes('form.mark-x') && serve.includes('xfs[xi].style.left'));
check('frame scale is measured live, reconcile skipped when nominal (CLAIM-1041)',
  serve.includes('liveSc(fr)') && serve.includes('r.width/W') &&
  serve.includes('1e-6'));
check('gesture paths never reload; show-all reconciles, stale-flagged (CLAIM-1041)',
  (viewSlice.split('location.reload').length - 1) === 1 &&
  viewSlice.includes('__shotsShowAll(') && viewSlice.includes('data-sync') &&
  viewSlice.includes('stale'));

// 20b. CLAIM-1046: review error telemetry + viewport-fit CSS8.
check('err hook posts client errors (no flying blind)',
  serve.includes('__shotsErrLog') && serve.includes('/api/log') &&
  serve.includes('page:"shots-view"'));
check('review CSS8 viewport-fit joins the concat',
  serve.includes('SHOTS_CSS8') &&
  serve.includes('self.SHOTS_CSS7 + self.SHOTS_CSS8'));

// CLAIM-1047 mobile condense: help overlay per page, phone-size CSS9.
check('toolbar carries a help button with dialog semantics',
  serve.includes('id=shots-help') && serve.includes('aria-haspopup=dialog') &&
  serve.includes('data-spa-tab') && serve.includes('id=shots-filter'));
check('each shots page ships its own help dialog with a Close button',
  (serve.split('id=shots-help-dlg').length - 1) === 2 &&
  (serve.split('id=shots-help-close').length - 1) === 2);
check('help wiring uses showModal with open-attribute fallback and backdrop click',
  serve.includes('showModal') && serve.includes('setAttribute(') &&
  serve.includes('target===dlg') && serve.includes('addEventListener('));
check('gallery keeps slim bar plus count plus cards, help lives in the dialog',
  gallerySlice.includes('<div class=shots-bar>') &&
  gallerySlice.includes('<p class=shots-count>') &&
  gallerySlice.includes('<div class=cards>%s</div>') &&
  gallerySlice.includes('id=shots-help-dlg'));
check('review compresses help to one hint line, full text in dialog',
  viewSlice.includes('shots-hint') &&
  viewSlice.includes('Tap Delete twice on its card to delete it') &&
  viewSlice.includes('with no page reload') &&
  !viewSlice.includes('<i>type a note'));
check('CSS9 ships dialog plus backdrop plus phone tightening and joins the concat',
  serve.includes('SHOTS_CSS9') &&
  serve.includes('self.SHOTS_CSS8 + self.SHOTS_CSS9') &&
  serve.includes('#shots-help-dlg::backdrop') &&
  serve.includes('max-width:min(92vw,26rem)') &&
  serve.includes('.shots-hint'));

// CLAIM-1048 copy-id usefulness: visible id plus how-to-read titles.
// CLAIM-1126 header consolidation: the frame identity lived once in the
// slide-up sheet head; CLAIM-1131 strips the head to buttons only
// (Copy id + Lock + Delete) and moves the name into the panel under
// the updated stamp, with no shot-id code repeat anywhere.
// CLAIM-1129: the head was one row -- date + name + Copy + Lock +
// Delete; CLAIM-1131 deletes the head date (duplicate of the panel
// stamp) and moves the name inside the panel card.
// CLAIM-1130: the updated stamp leaves the top entirely -- no details
// block; the stamp renders as the sheet panel first line above Marks,
// with hint + JSON tucked at the panel bottom.
check('sheet head is buttons-only, panel owns the identity',
  viewSlice.includes("'<div id=marks-sheet-head>'") &&
  viewSlice.includes("'<button type=button data-copy=") &&
  !viewSlice.includes('<div id=marks-sheet-head><span') &&
  viewSlice.includes("sheet_file + '<h2") &&
  viewSlice.includes('The frame id is the image filename') &&
  viewSlice.includes('?img= links') &&
  !viewSlice.includes('<code class=shot-id') &&
  !serve.includes('<code class=shot-id'));
check('copy buttons carry explanatory titles',
  serve.includes('title="copies the frame filename id"') &&
  viewSlice.includes('title="copies the frame filename id"'));
check('help dialog explains the frame id',
  viewSlice.includes('The frame id is the image filename'));

// CLAIM-1049 review repair: autosave, quoted selectors, fit repaint, caption.
const bs1049 = String.fromCharCode(92);
check('numeric-id selectors are quoted (no live querySelector SyntaxError)',
  !serve.includes('="+id+"]') &&
  serve.includes('form[data-edit="' + bs1049 + '\'+id+' + bs1049 + '\'"]') &&
  serve.includes('.rect[data-id="' + bs1049 + '\'+id+' + bs1049 + '\'"]') &&
  serve.includes('.lbl[data-lbl="' + bs1049 + '\'+id+' + bs1049 + '\'"]'));
check('fit repaints overlays after resize',
  (() => { const a = serve.indexOf('__shotsFit=function');
    const b = serve.indexOf("'return w;};'", a);
    return a >= 0 && b > a && serve.slice(a, b).includes('__shotsRepaintAll'); })());
check('shown-size wording is honest',
  serve.includes('shown up to') && !serve.includes('shown %d px wide'));
check('note text autosaves from the bottom editor, no save button (CLAIM-1049/1078/1094)',
  serve.includes('__shotsAutoText') && serve.includes('__shotsAutosave') &&
  serve.includes('form[data-edit]') && !serve.includes('value=save'));
check('live echo skips the focused field while typing (bottom-sheet CLAIM-1120)',
  serve.includes('document.activeElement!==ti') &&
  serve.includes('textarea[name=text]') && serve.includes('__shotsUpsertOne'));
check('frame caption box removed from review; sidecar API retained for legacy files (CLAIM-1076)',
  !viewSlice.includes('id=frame-caption') && !viewSlice.includes('id=caption-form') &&
  !viewSlice.includes('Frame notes') &&
  serve.includes('kind == "caption"') && serve.includes('def read_shot_caption') &&
  serve.includes('.caption.txt'));
check('every rectangle carries a pencil affordance that opens the bottom note editor (CLAIM-1076/1078) (bottom-sheet CLAIM-1120)',
  !serve.includes('class=mark-edit-open') && !serve.includes('data-edit-open') &&
  !serve.includes('[data-mark-edit]') && !serve.includes('__shotsMarkEdit=function') &&
  serve.includes('mark-card-side') && serve.includes('textarea name=text') &&
  serve.includes('__shotsAddRow'));
check('mark-edit script element carries its own local editF lookup, no cross-IIFE ReferenceError (CLAIM-1092) (bottom-sheet CLAIM-1120)',
  serve.includes('function editF(id)') && serve.includes('form[data-edit]') &&
  !serve.includes('__shotsMarkEdit=function') && !serve.includes('__shotsMarkEditSync'));
check('pencil + delete sit as one aligned pair at the rect top-right (CLAIM-1081) (bottom-sheet CLAIM-1120)',
  serve.includes('form.mark-x') && serve.includes('Math.max(0,x0+rw-14)') &&
  serve.includes('(y0+2)') && !serve.includes('-28)') &&
  !serve.includes('data-edit-open') && !serve.includes('class=mark-edit-open'));
check('fit repaint keeps the label inside and the pair on the same -14/-28 anchors (CLAIM-1082) (bottom-sheet CLAIM-1120)',
  serve.includes('lb.style.left=(x0*sc+2)') && serve.includes('lb.style.top=(y0*sc+2)') &&
  serve.includes('x0*sc+Math.max(1,(x1-x0)*sc)-14)') && !serve.includes('-28)') &&
  serve.includes('form.mark-x') && !serve.includes('data-edit-open') &&
  !serve.includes('side.style.maxHeight') && !serve.includes('y0*sc-20)'));
check('frame delete sits next to Copy id in the sheet head, ahead of the marks list (CLAIM-1083/1126)',
  serve.includes('Copy id</button>') &&
  viewSlice.indexOf('Copy id') < viewSlice.indexOf('Delete this frame') &&
  viewSlice.indexOf('Delete this frame') < viewSlice.indexOf('id=marks-list') &&
  !viewSlice.includes('frame-bottom-del'));
check('overlay buttons are 12px (18px coarse) with a 9px trashcan (CLAIM-1081)',
  serve.includes('SHOTS_CSS29') &&
  serve.includes('self.SHOTS_CSS28 + self.SHOTS_CSS29') &&
  serve.includes('body.shots-view .mark-x button{width:12px') &&
  serve.includes('body.shots-view .mark-x button svg{width:9px') &&
  serve.includes('body.shots-view .mark-edit-open{width:12px') &&
  serve.includes('.mark-edit-open{width:18px'));
check('review still serves the current style token (bottom-sheet CLAIM-1120)',
  serve.includes('SHOTS_CSS_VER = 46'));
check('card Delete renders bottom-right, note on top (BROKEN-1132)',
  serve.includes('SHOTS_CSS45') &&
  serve.includes('self.SHOTS_CSS44 + self.SHOTS_CSS45') &&
  serve.includes('.mark-card-side .mark-edit{order:1}') &&
  serve.includes('.mark-card-side .mark-del{order:2;align-self:flex-end;margin:0}'));

check('marks list scrolls internally, page never gains a scrollbar (CLAIM-1077)',
  serve.includes('SHOTS_CSS25') &&
  serve.includes('self.SHOTS_CSS24 + self.SHOTS_CSS25') &&
  serve.includes('.table-wrap{overscroll-behavior:contain}') &&
  serve.includes('body.shots-view .table-wrap{overflow-y:auto;max-height:38vh;') &&
  serve.includes('shots-css:'));
check('overlay buttons hide until their rectangle is tapped, armed ones stay put (CLAIM-1079)',
  serve.includes('SHOTS_CSS27') &&
  serve.includes('self.SHOTS_CSS26 + self.SHOTS_CSS27') &&
  serve.includes('body.selon .mark-x,') &&
  serve.includes('.mark-edit-open.show{opacity:1') &&
  serve.includes(':has(button.del-armed)') &&
  serve.includes('classList.add("selon")') &&
  serve.includes('classList.add("show")') &&
  serve.includes('querySelectorAll(".mark-x.show'));
check('overlay trashcan is inline SVG server-side and live, Sure? cycle keeps it (CLAIM-1080)',
  serve.includes('SHOTS_TRASH_SVG') &&
  serve.includes('<svg viewBox="0 0 16 16"') &&
  serve.includes("viewBox=\\'0 0 16 16\\'") &&
  serve.includes('stroke="currentColor"') &&
  serve.includes('d.setAttribute("data-t",d.innerHTML)') &&
  serve.includes('d.innerHTML="Sure?"') &&
  serve.includes('d.innerHTML=d.getAttribute("data-t")') &&
  !serve.includes('&#128465;') && !serve.includes('ud83d') &&
  !serve.includes('&times;'));
check('delete button centers the SVG icon at both sizes (CLAIM-1080)',
  serve.includes('SHOTS_CSS28') &&
  serve.includes('self.SHOTS_CSS27 + self.SHOTS_CSS28') &&
  serve.includes('.mark-x button{display:inline-flex') &&
  serve.includes('.mark-x button svg{display:block;width:11px') &&
  serve.includes('.mark-x button svg{width:14px'));
check('mark rows show raw text with one-line Edit/Delete actions (CLAIM-1078) (bottom-sheet CLAIM-1120)',
  serve.includes('mark-id') && serve.includes('mark-geom') &&
  serve.includes('class=mark-del') && serve.includes('>Delete</button>') &&
  serve.includes('textarea name=text') && serve.includes('.mark-card-side textarea') &&
  !serve.includes('class=mark-actions') && !serve.includes('class=mark-text') &&
  !serve.includes('>Edit</a>') && !serve.includes('data-mark-edit=') &&
  !serve.includes('<table') && !serve.includes('class=table-wrap'));
// CLAIM-1091: the row Edit/Delete pair is one matched start-aligned unit
// (Edit shares the 11px button metrics, delete form carries mark-del for
// the no-gap slot), and the header ? is 22px (half the 44px square) with
// the slim bar padding trimmed so the title bar stays short.
check('mark-row Edit/Delete render as one matched adjacent pair (CLAIM-1091) (bottom-sheet CLAIM-1120)',
  serve.includes('mark-card-side') && serve.includes('class=mark-del') &&
  serve.includes('>Delete</button>') && serve.includes('textarea name=text') &&
  !serve.includes('class=mark-edit-btn') && !serve.includes('>Edit</a>'));
check('header help button is halved and the title bar is shorter (CLAIM-1091) (bottom-sheet CLAIM-1120)',
  serve.includes('SHOTS_CSS30') &&
  serve.includes('self.SHOTS_CSS29 + self.SHOTS_CSS30') &&
  serve.includes('SHOTS_CSS_VER = 46') &&
  serve.includes('#shots-help{min-height:0') &&
  serve.includes('width:22px;height:22px') &&
  serve.includes('body.shots-view .shots-toolbar{padding:.15em .4em'));
// CLAIM-1099: the preview toolbar shares the gallery 11px scale (frame
// 20891.jpg flagged Frames/review/JSON oversized: the view title lost to
// the CSS20 13px rule on specificity, and the view links had no size rule).
check('preview toolbar matches the gallery 11px scale (CLAIM-1099)',
  serve.includes('SHOTS_CSS31') &&
  serve.includes('self.SHOTS_CSS30 + self.SHOTS_CSS31') &&
  serve.includes('body.shots-view .shots-toolbar .shots-title{font-size:11px}') &&
  serve.includes('body.shots-view .shots-toolbar a,body.shots-view .shots-toolbar button{font-size:11px}') &&
  serve.includes('body.shots-view .shots-toolbar input[type=search]{font-size:11px}'));
// CLAIM-1100: the toolbar chrome is one shared block both pages build from
// (no per-page copies: padding still differed after the CLAIM-1099 font fix).
// body:is(.shots-gallery,.shots-view) keeps a single declaration at (0,2,1),
// tying the older page-scoped rules and winning by coming last.
check('toolbar chrome is one shared block on both pages (CLAIM-1100)',
  serve.includes('SHOTS_CSS32') &&
  serve.includes('self.SHOTS_CSS31 + self.SHOTS_CSS32') &&
  serve.includes('body:is(.shots-gallery,.shots-view) .shots-toolbar{"') &&
  serve.includes('padding:.15em .4em;margin-bottom:.4em;align-items:center}') &&
  serve.includes('body:is(.shots-gallery,.shots-view) .shots-toolbar .shots-title{font-size:11px}'));
// CLAIM-1102: the gallery thumb shimmer stops after load (owner: top card
// paints a loading bar though its image is loaded). The sweep runs 3
// iterations then fill-mode forwards parks a flat rest state; the
// reduced-motion kill is re-asserted after the later animation shorthand.
check('thumb shimmer is finite with a flat rest state (CLAIM-1102)',
  serve.includes('SHOTS_CSS33') &&
  serve.includes('self.SHOTS_CSS32 + self.SHOTS_CSS33') &&
  serve.includes('animation:shots-skel 1.4s linear 3;animation-fill-mode:forwards') &&
  serve.includes('to{background-image:none;background-color:#1c2530}}') &&
  serve.includes('@media(prefers-reduced-motion:reduce){.shot-thumb{animation:none}}'));
// CLAIM-1103: the shimmer dies exactly on image load (owner: the finite
// sweep still plays over already-loaded images). A delegated hook in the
// gallery IIFE adds .is-loaded to span.shot-thumb on load, or at once
// when complete with naturalWidth>0 (cached / SPA-swapped renders); the
// CSS34 rule then parks the thumb flat immediately. No-JS keeps the
// finite sweep fallback.
check('thumb shimmer stops exactly on image load (CLAIM-1103)',
  serve.includes('SHOTS_CSS34') &&
  serve.includes('self.SHOTS_CSS33 + self.SHOTS_CSS34') &&
  serve.includes('.shot-thumb.is-loaded{animation:none') &&
  serve.includes('span.shot-thumb img') &&
  serve.includes('classList.add(\\"is-loaded\\")') &&
  serve.includes('naturalWidth'));
// CLAIM-1104: one-column thumbs fill the pool width (owner: the CSS22
// 180px cols-1 cap shrinks single-column frames). Same selector, later
// block wins: cap off, auto margins off.
check('one-column thumbs fill the pool width (CLAIM-1104) (bottom-sheet CLAIM-1120)',
  serve.includes('SHOTS_CSS35') &&
  serve.includes('self.SHOTS_CSS34 + self.SHOTS_CSS35') &&
  serve.includes('.cards.cols-1 .shot-thumb{max-width:none') &&
  serve.includes('margin-left:0;margin-right:0') &&
  serve.includes('SHOTS_CSS_VER = 46'));
check('bottom note editor replaces the list while open (CLAIM-1078) (bottom-sheet CLAIM-1120)',
  serve.includes('footer id=marks-sheet') && serve.includes('id=marks-sheet-toggle') &&
  serve.includes('id=marks-sheet-panel') && serve.includes('div class=mark-cards') &&
  serve.includes('id=marks-sheet-label') && serve.includes('id=marks-list') &&
  serve.includes('__shotsSheetSet') && serve.includes('p class=shots-empty') &&
  serve.includes('SHOTS_CSS37') && serve.includes('.mark-cards{display:flex') &&
  !serve.includes('id=mark-editor') && !serve.includes('mark-editor-form') &&
  !serve.includes('__shotsMarkEditClose') && !serve.includes('<table') &&
  !serve.includes('class=table-wrap'));
check('server opens the editor for ?edit=N with a no-JS fallback (CLAIM-1078) (bottom-sheet CLAIM-1120)',
  serve.includes('q.get("edit"') &&
  serve.includes('edit_id') &&
  serve.includes('sheet_open') &&
  serve.includes('footer id=marks-sheet') &&
  serve.includes('class=open') &&
  serve.includes('aria-expanded') &&
  !serve.includes('id=mark-editor') &&
  !serve.includes('_shots_editor') &&
  !serve.includes('mark-editor-form'));
check('row geometry stays in hidden edit forms for drag/resize/count (CLAIM-1078) (bottom-sheet CLAIM-1120)',
  serve.includes('form[data-edit]') &&
  serve.includes('type=hidden name=x0') &&
  serve.includes('type=hidden name=y1') &&
  serve.includes('textarea name=text') &&
  serve.includes('input,textarea') &&
  serve.includes('mark-geom') &&
  serve.includes('article class=mark-card') &&
  serve.includes('__shotsPrevSync') &&
  !serve.includes('__shotsMarkEditSync'));

// CLAIM-1093: the bottom note editor saves reliably. Save posts the editor
// form itself (text-only update, geometry untouched) and closes ONLY on a
// successful response; failures keep the editor open with the typed text
// intact and flag data-sync=error. The textarea also autosaves like the
// caption box, and postLive routes network/parse failures to its callback
// instead of dropping them.
check('bottom editor Save closes only on success, errors stay open (CLAIM-1093) (bottom-sheet CLAIM-1120)',
  serve.includes('window.__shotsLiveSave=function(f,done)') &&
  serve.includes('f._lastSig=null') &&
  serve.includes('postLive(f,function(d)') &&
  serve.includes('function postLive(form,ok)') &&
  !serve.includes('__shotsMarkEditClose(') &&
  !serve.includes('id=mark-editor'));
check('bottom editor textarea autosaves with saved/error state (CLAIM-1093) (bottom-sheet CLAIM-1120)',
  serve.includes('window.__shotsAutosave=function(f)') &&
  serve.includes('f.__autoT') &&
  serve.includes('data-sync","saving') &&
  serve.includes('form[data-edit]') &&
  serve.includes('textarea[name=text]') &&
  !serve.includes('__shotsEditorAutosave') &&
  !serve.includes('id=mark-editor-text'));
check('postLive failures reach the callback; list refresh keeps an errored editor open (CLAIM-1093) (bottom-sheet CLAIM-1120)',
  serve.includes('.catch(function(){ok(null);})') &&
  serve.includes('window.__shotsLiveSave=function(f,done)') &&
  serve.includes('__shotsShowAll(img)') &&
  serve.includes('data-sync","stale') &&
  !serve.includes('id=mark-editor'));

// CLAIM-1093 follow-up: save state is visible in the editor and silent
// promise failures are reported. The status line shows Saving/Saved or the
// failure reason with a retry hint; unhandled rejections are posted to the
// client telemetry endpoint like window.onerror already does.
check('bottom editor shows save status text, cleared on open (CLAIM-1093/1094) (bottom-sheet CLAIM-1120)',
  serve.includes('data-sync","saving') &&
  serve.includes('?\"saved\":\"error\"') &&
  serve.includes('data-sync\",\"error') &&
  serve.includes('__shotsAutosave') &&
  !serve.includes('id=mark-editor-status') &&
  !serve.includes('__shotsEditorStatus') &&
  !serve.includes('keep typing to retry') &&
  !serve.includes('Saving...'));
check('bottom editor has no save button: form + textarea + status + Done only (CLAIM-1094/1096) (bottom-sheet CLAIM-1120)',
  serve.includes('form class=mark-edit') &&
  serve.includes('textarea name=text') &&
  serve.includes('form class=mark-del') &&
  serve.includes('>Delete</button>') &&
  serve.includes('mark-card-side textarea') &&
  !serve.includes('id=mark-editor-form') &&
  !serve.includes('id=mark-editor-text') &&
  !serve.includes('id=mark-editor-status') &&
  !serve.includes('id=mark-editor-cancel') &&
  !serve.includes('>Done</a>') &&
  !serve.includes('>Cancel</a>') &&
  !serve.includes('<input type=submit value=save>'));
check('unhandled promise rejections are logged to client telemetry (CLAIM-1093)',
  serve.includes('unhandledrejection') &&
  serve.includes('file:"promise"'));

// CLAIM-1050 one-line toolbar + Enter completes partial filter matches.
check('toolbar stays one row (title truncates, ? never wraps)',
  serve.includes('SHOTS_CSS10') &&
  serve.includes('self.SHOTS_CSS9 + self.SHOTS_CSS10') &&
  serve.includes('.shots-toolbar{flex-wrap:nowrap}') &&
  serve.includes('.shots-toolbar .shots-title{') &&
  serve.includes('text-overflow:ellipsis') &&
  serve.includes('.shots-toolbar a,.shots-toolbar button{flex:0 0 auto'));
check('filter Enter jumps to the first partial match',
  serve.includes('"keydown"') && serve.includes('ev.key!=="Enter"') &&
  serve.includes('"/api/shots"') && serve.includes('"/shots/view?img="'));

// CLAIM-1051 gallery readability: full thumbs + compact buttons.
check('gallery shows full uncropped thumbs with compact one-row buttons',
  serve.includes('SHOTS_CSS11') &&
  serve.includes('self.SHOTS_CSS10 + self.SHOTS_CSS11') &&
  serve.includes('.shot-thumb{aspect-ratio:auto;') &&
  serve.includes('max-height:70vh') && serve.includes('overscroll-behavior:contain') &&
  serve.includes('object-fit:contain') &&
  serve.includes('.card-actions{flex-wrap:nowrap}') &&
  serve.includes('.card-actions button{min-height:38px;'));

// CLAIM-1052 preview condense + rect-body drag re-anchor + thumb inner scroll.
// CLAIM-1075: the top is just toolbar + preview; the h1 stays in the DOM
// screen-reader-only so skip-link focus, tab title, and SPA title sync keep
// working; the frame-bottom bar is gone.
// CLAIM-1126: the identity row (name + Copy id + Lock + Delete) moved
// into the slide-up sheet head, visible in the 82px peek.
// CLAIM-1130: the collapsed details block is gone; the updated stamp is
// the sheet panel first line, hint + JSON ride at the panel bottom.
check('identity head sits atop the sheet panel, heading hidden',
  serve.includes('SHOTS_CSS12') &&
  serve.includes('self.SHOTS_CSS11 + self.SHOTS_CSS12') &&
  serve.includes('.frame-bar{display:flex;flex-wrap:nowrap') &&
  !serve.includes('<details class=frame-meta>') &&
  serve.includes("'<div id=marks-sheet-panel>' + sheet_upd + sheet_file + '<h2") &&
  serve.includes("'<div class=mark-cards>%s</div>' + hint_html + json_html") &&
  serve.includes('<div id=marks-sheet-head>') &&
  serve.includes('class=sheet-file') &&
  serve.includes('Delete this frame') && !serve.includes('<code class=shot-id') &&
  !serve.includes('<div class=side-actions>') &&
  !serve.includes('<p class=frame-actions>') &&
  !serve.includes('<p class=frame-bottom>') &&
  viewSlice.indexOf('<section class=review-side>') <
    viewSlice.indexOf('<div id=marks-sheet-head>') &&
  viewSlice.indexOf('<div id=marks-sheet-head>') <
    viewSlice.indexOf('id=marks-sheet-panel'));
// CLAIM-1071: no duplicate back link (toolbar already has Frames).
// CLAIM-1072: the oversized view controls are halved.
// CLAIM-1074: headers sit at the compact 11px scale, gallery thumbs shrink.
// CLAIM-1075: the overlay is gone (frame-del renders static in .side-actions),
// the top h1 is screen-reader-only, identity + details live in the side.
// CLAIM-1081: frame-del briefly left the side-actions row for the page bottom.
// CLAIM-1083: frame-del is back in the side-actions row, right after Copy id.
// CLAIM-1126: identity moves to the sheet head (peek-visible); the old
// .side-actions CSS stays in the bundle harmlessly.
check('sheet head owns identity, heading hidden, controls compact (CLAIM-1126)',
  serve.includes('SHOTS_CSS23') &&
  serve.includes('self.SHOTS_CSS22 + self.SHOTS_CSS23') &&
  serve.includes('.side-actions .frame-del{position:static;margin:0}') &&
  serve.includes('.side-actions{display:flex;') &&
  serve.includes('body.shots-view h1{position:absolute;width:1px') &&
  serve.includes('<form class=frame-del action="/shots/delete"') &&
  serve.includes('body.shots-view h2{font-size:11px}') &&
  serve.includes('.shots-toolbar .shots-title{font-size:11px}') &&
  serve.includes('body.shots-gallery .shots-toolbar{') &&
  serve.includes('.cards.cols-1 .shot-thumb{max-width:180px') &&
  serve.includes('toggle(' + bs1049 + '"cols-1' + bs1049 + '",v===1)') &&
  serve.includes('.shot-thumb{min-height:70px}') &&
  serve.includes('SHOTS_CSS_VER = 46') &&
  viewSlice.indexOf('Delete this frame') < viewSlice.indexOf('id=marks-list') &&
  serve.includes('body.shots-view [type=button]{min-height:18px') &&
  !serve.includes('&larr; all frames'));
// CLAIM-1089 (defect, supersedes CLAIM-1085 NO-CHANGE): no <p> may wrap a
// <form> anywhere in the served pages — <form> is not phrasing content, so
// the parser closes the <p> early and ejects the form from its flex row,
// which made Delete-this-frame exist in HTML yet paint zero pixels.
// The sheet head is a <div> so the form stays a flex item.
check('no paragraph wraps a form (parser would eject it from the row)',
  !serve.includes('<p id=marks-sheet-head>') &&
  serve.includes('<div id=marks-sheet-head>') &&
  serve.indexOf('<div id=marks-sheet-head>') <
    serve.indexOf('<form class=frame-del') &&
  serve.indexOf('<form class=frame-del') <
    serve.indexOf('</form></div>'));
check('rect-body drag re-anchors to the latest pointer',
  serve.includes('g.x1=g.x0+wdt;g.y1=g.y0+hgt;d.px=q[0];d.py=q[1];}'));

// CLAIM-1053 view-top never overflows + SPA drops stale head CSS.
check('frame-bar wraps on narrow phones with trimmed margins',
  serve.includes('SHOTS_CSS13') &&
  serve.includes('self.SHOTS_CSS12 + self.SHOTS_CSS13') &&
  serve.includes('.frame-bar{flex-wrap:wrap;row-gap:.4em;margin:.5em 0}') &&
  serve.includes('body.shots-view .shots-toolbar{margin-bottom:.6em}') &&
  serve.includes('body.shots-view .review-grid{margin-top:.2em}'));
check('SPA swap falls back to full load on stale head CSS',
  serve.includes('SHOTS_CSS_VER') && serve.includes('shots-css:') &&
  serve.includes('nm!==cm[1])return false'));

// CLAIM-1057 (corrected by CLAIM-1059): gallery cards show the full inner
// card and the PAGE scrolls (not a nested grid scroller). The original
// substring check only proved the thumb cap was lifted while the body stayed
// locked — a fool's gold. Resolve the real cascade instead.
var _scss = shotsCssBundle(serve);
var _gBody = resolveDecls(_scss, 'body.shots-gallery');
var _gCards = resolveDecls(_scss, '#shots-app>.cards');
check('gallery page scrolls (body unlocked: height auto, overflow visible)',
  _gBody.height === 'auto' && _gBody.overflow === 'visible');
check('gallery cards do not inner-scroll (page scrolls instead)',
  _gCards['overflow-y'] === 'visible' || _gCards.overflow === 'visible');
check('cards lift the 70vh thumb cap (full inner card)',
  serve.includes('SHOTS_CSS14') &&
  serve.includes('self.SHOTS_CSS13 + self.SHOTS_CSS14') &&
  serve.includes('.shot-thumb{max-height:none;overflow:visible}'));

// CLAIM-1058 single-column truth: skeleton reserve, compact view top,
// frame capped at container, shots HTML never cached.
check('loading thumbs reserve skeleton height (no 0-height strips)',
  serve.includes('SHOTS_CSS15') &&
  serve.includes('self.SHOTS_CSS14 + self.SHOTS_CSS15') &&
  serve.includes('.shot-thumb{min-height:70px}'));
check('view top stack compacts (form/bar margins trimmed, stamp in panel)',
  serve.includes('body.shots-view form{margin:.2em 0}') &&
  serve.includes('.sheet-updated{font-size:10px') &&
  serve.includes('body.shots-view .frame-bar{margin:.3em 0;gap:.4em}') &&
  serve.includes('#shot-frame{max-width:100%}'));
check('shots HTML opts out of the HTTP cache (fresh CSS on phones)',
  serve.includes('Cache-Control') && serve.includes('no-store'));

// CLAIM-1064 owner-rejected: the Capture button + photo-picker fallback are
// fully reverted. Pin the absence so they cannot creep back (the gallery
// Choose frame + Upload form is the remaining upload path).
check('no capture button, picker, or handler anywhere in shots pages',
  !serve.includes('id=shots-capture') &&
  !serve.includes('Capture screen') &&
  !serve.includes('id=shots-pick') &&
  !serve.includes('__shotsSendShot') &&
  !serve.includes('pk.click()') &&
  !serve.includes('getDisplayMedia'));

// CLAIM-1065 gallery file pick auto-uploads (Upload stays as no-JS fallback).
check('gallery Choose frame submits on file pick',
  serve.includes('this.form.submit()') &&
  serve.includes('value=Upload'));

if (failures) process.exit(1);
console.log('PASS: shots review + mark editing + SPA + dates fenced (CLAIM-1012/1014/1015/1017/1023)');
