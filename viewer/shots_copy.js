/* Shared shot copy-prompt builder (single source of truth for viewer/ and tools/serve.py /shots/). */
window.__shotsCopyText=function(id){
id=String(id||"");
var enc=encodeURIComponent(id);
var dims="";
var d=(typeof document!=="undefined"&&document&&document.querySelector)?document.querySelector(".shot-dims"):null;
if(d){var m=(d.textContent||"").match(/(\d+)x(\d+)\s*px/);if(m)dims=m[1]+"x"+m[2];}
var lines=["TesseraSlice frame id: "+id];
lines.push("1) Read marks + caption JSON FIRST (natural-pixel coords): tools/shots/notes/"+id+".json (or /api/shots/notes?img="+enc+").");
lines.push("2) Then open the image: tools/shots/img/"+id+" (or /shots/view?img="+enc+").");
if(dims)lines.push("Image: "+dims+" px (natural size; the viewer scales it to fit the screen).");
lines.push("A frame is one full-page capture. Marks are stored in natural pixels, not screen pixels.");
return lines.join(" ");
};
