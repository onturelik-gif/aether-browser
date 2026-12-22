
const {chromium} = require(process.env.AETHER_VISUAL_PLAYWRIGHT || "playwright");
const fs = require("node:fs/promises");
const path = require("node:path");
const {spawnSync} = require("node:child_process");

// Visual declarations and paths from Aether v1.0.37 (cbb6095), only.
// No original page script or action handling is used here or in the image.
const shapes = [
  '<path d="M19 12H5"/><path d="m12 19-7-7 7-7"/>',
  '<path d="M5 12h14"/><path d="m12 5 7 7-7 7"/>',
  '<path d="M21 12a9 9 0 1 1-2.64-6.36"/><path d="M21 3v6h-6"/>',
  '<path d="M14.5 4h-5L7 7H4a2 2 0 0 0-2 2v9a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2V9a2 2 0 0 0-2-2h-3l-2.5-3z"/><circle cx="12" cy="13" r="3"/>',
];
const menuStyle = "position:fixed;z-index:2147483647;width:228px;padding:5px;border-radius:12px;background:rgba(28,28,32,0.96);border:1px solid rgba(255,255,255,0.12);box-shadow:0 14px 36px rgba(0,0,0,0.52);display:flex;flex-direction:column;gap:2px;user-select:none;backdrop-filter:blur(14px);";
const iconStyle = "flex:1;height:34px;border:0;border-radius:8px;background:transparent;color:rgb(228,228,231);display:grid;place-items:center;cursor:pointer;padding:0;transition:background-color 100ms ease;";
const rowStyle = "width:100%;height:32px;padding:0 12px;border:0;border-radius:7px;background:transparent;color:rgb(244,244,245);font:500 13px/1 -apple-system,BlinkMacSystemFont,'Segoe UI',sans-serif;text-align:left;cursor:pointer;transition:background-color 100ms ease;";
const topStyle = "display:flex;align-items:center;gap:2px;padding-bottom:3px;";
const sepStyle = "height:1px;margin:2px 4px;background:rgba(255,255,255,0.1);";
const baseLabels = ["Geri", "İleri", "Yenile", "Ekran görüntüsü al"];
const bitmapDir = __dirname;

function svg(paths) {
  return '<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" style="pointer-events:none">' + paths + "</svg>";
}

async function main() {
  const browser = await chromium.launch({headless:true, args:["--disable-background-networking"]});
  try {
    for (const dpi of [96,120,144,168,192,216,240,288,384]) {
      const context = await browser.newContext({ viewport:{width:400,height:460}, deviceScaleFactor:dpi/96 });
      await context.route("**/*", route=>route.abort());
      const page = await context.newPage();
      const tmp = await fs.mkdtemp(path.join(require("node:os").tmpdir(), "aether-menu-visual-"));
      try {
        const markup = "<!doctype html><meta charset=utf-8><style>html,body{margin:0;background:#000}.orig:hover{background:rgba(255,255,255,0.1)!important}</style>" +
          '<div id="menu" style="' + menuStyle + 'left:16px;top:16px;">' +
          '<div style="' + topStyle + '">' + shapes.map((s,i)=>'<button type="button" class="orig" aria-label="'+baseLabels[i]+'" style="'+iconStyle+'">'+svg(s)+'</button>').join("") + '</div>' +
          '<div style="' + sepStyle + '"></div><button type="button" class="orig" style="'+rowStyle+'">İncele</button></div>';
        await page.setContent(markup);
        await page.evaluate(() => document.fonts.ready);
        const shell = page.locator("#menu");
        const box = await shell.boundingBox();
        if (box.width !== 240 || box.height !== 90) throw new Error("v1.0.37 dimensions changed: " + JSON.stringify(box));
        const states=[];
        await page.mouse.move(390,450);
        const normal=path.join(tmp,"normal.png");
        await shell.screenshot({path:normal});
        states.push(normal);
        for (let n=0;n<5;n++) {
          await shell.getByRole("button").nth(n).hover();
          await page.waitForTimeout(135);
          const file=path.join(tmp,"hover-"+n+".png");
          await shell.screenshot({path:file});
          states.push(file);
        }
        const out=path.join(bitmapDir, "menu-"+dpi+".png");
        const py = spawnSync("python",["-c", [
          "from PIL import Image",
          "import sys",
          "imgs=[Image.open(p).convert('RGB') for p in sys.argv[2:]]",
          "out=Image.new('RGB',(imgs[0].width,sum(x.height for x in imgs)))",
          "y=0",
          "for x in imgs:",
          " out.paste(x,(0,y)); y+=x.height",
          "out.save(sys.argv[1],optimize=True)",
          "print(sys.argv[1], imgs[0].size, out.size)",
        ].join("\n"), out,...states],{encoding:"utf8"});
        if (py.status!==0) throw new Error(py.stdout+"\n"+py.stderr);
        console.log(py.stdout.trim());
      } finally {
        // Only the owned ephemeral page and profiles leave the process.
        await context.close();
      }
    }
  } finally { await browser.close() }
}
main().catch(err=>{ console.error(err); process.exitCode=1; });

