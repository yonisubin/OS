// Headless browser test of the Rux32 web version (desktop and phone).
// Usage: node tests/web/smoke.cjs <url> <screenshot-dir>
const { chromium, devices } = require("playwright");

const url = process.argv[2];
const shots = process.argv[3] || ".";

async function waitText(page, text, timeout) {
  await page.waitForFunction((t) => window.term && window.term.text.includes(t), text, { timeout });
}

async function typeLine(page, line) {
  await page.click("#term");
  await page.keyboard.type(line);
  await page.keyboard.press("Enter");
}

async function run(name, contextOptions, { selftest }) {
  const browser = await chromium.launch();
  const ctx = await browser.newContext(contextOptions);
  const page = await ctx.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  const t0 = Date.now();
  await page.goto(url);
  await waitText(page, "$ ", 180000);
  console.log(`[${name}] booted to a shell in ${((Date.now() - t0) / 1000).toFixed(1)} s`);

  await typeLine(page, "echo web-ok-$((6 * 7))");
  await waitText(page, "web-ok-42", 60000);
  console.log(`[${name}] command output ok`);

  // Persistence: write a file, reload the page, read it back.
  await typeLine(page, `echo saved-${name} > /root/web.txt; sync; echo written`);
  await waitText(page, "\nwritten", 60000);
  await page.waitForTimeout(2500); // let the worker store the blocks
  await page.reload();
  await waitText(page, "$ ", 180000);
  await typeLine(page, "cat /root/web.txt");
  await waitText(page, `saved-${name}`, 60000);
  console.log(`[${name}] disk changes survived a reload`);

  // Graphical screen: present, switchable, takes pointer and key input
  // without breaking the terminal. (Pixels come with the G2 kernel driver.)
  const size = await page.evaluate(() => window.display.available && document.getElementById("screen").getBoundingClientRect());
  if (!size) throw new Error("no display device");
  await page.click("#btn-view");
  await page.waitForFunction(() => window.display.active);
  const box = await page.locator("#screen").boundingBox();
  if (!box || box.width < 100 || box.height < 75) throw new Error(`screen too small: ${JSON.stringify(box)}`);
  await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
  await page.keyboard.press("KeyA");
  await page.click("#btn-view");
  await typeLine(page, "echo back-$((2 + 3))");
  await waitText(page, "back-5", 60000);
  console.log(`[${name}] screen view ok (${Math.round(box.width)}x${Math.round(box.height)} css px)`);

  if (selftest) {
    await page.click("#btn-selftest");
    await page.waitForFunction(() => window.selftestResult === "PASS" || window.selftestResult === "FAIL", null, {
      timeout: 600000,
    });
    const r = await page.evaluate(() => window.selftestResult);
    console.log(`[${name}] self-test: ${r}`);
    if (r !== "PASS") throw new Error("self-test failed");
    await waitText(page, "--- self-test", 1000);
  }
  await page.screenshot({ path: `${shots}/web-${name}.png` });
  if (errors.length) throw new Error(`page errors: ${errors.join("; ")}`);
  await browser.close();
}

(async () => {
  try {
    await run("desktop", { viewport: { width: 1280, height: 800 } }, { selftest: false });
    await run("phone", { ...devices["Pixel 7"] }, { selftest: true });
    console.log("browser test passed");
  } catch (e) {
    console.error("browser test FAILED:", e.message);
    process.exit(1);
  }
})();
