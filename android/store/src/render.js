const { chromium } = require('playwright');
(async () => {
  const dir = process.argv[2], out = process.argv[3];
  const b = await chromium.launch();
  for (const [name, w, h, file] of [['icon', 512, 512, 'icon-512.png'], ['feature', 1024, 500, 'feature-graphic-1024x500.png']]) {
    const p = await b.newPage({ viewport: { width: w, height: h }, deviceScaleFactor: 1 });
    await p.goto('file://' + dir + '/' + name + '.html');
    await p.waitForTimeout(300);
    await p.screenshot({ path: out + '/' + file, omitBackground: name === 'icon', clip: { x: 0, y: 0, width: w, height: h } });
  }
  await b.close();
})();
