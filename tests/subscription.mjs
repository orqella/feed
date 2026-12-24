import assert from "node:assert/strict";
import test from "node:test";
const { chromium } = await import(process.env.PLAYWRIGHT_MODULE || "playwright");

test("first subscription needs only a public URL, with no fetch on sample preview", async t => {
  const browser = await chromium.launch({ executablePath: process.env.CHROMIUM_PATH });
  t.after(() => browser.close());
  const page = await browser.newPage({ viewport: { width: 360, height: 680 } });
  page.setDefaultTimeout(4000);
  const errors = [];
  page.on("pageerror", e => errors.push(e.message));
  await page.addInitScript(() => {
    const context = { node:{name:"Studio"}, module:{granted_permissions:["backend"]} };
    window.writes = [];
    window.sources = [];
    window.orqella = {
      ready(fn) { fn(context); },
      onContext(fn) { window.pause = paused => fn({...context, paused}); },
      async call(method, args) {
        if (method.startsWith("storage.")) return null;
        if (method !== "backend.request") throw new Error(method);
        if (args.method === "POST") {
          writes.push(args);
          sources.push({id:"one", name:args.body.name, enabled:true});
          return sources[0];
        }
        return { sources, items:[], channels:[], storage:{} };
      },
    };
  });
  await page.goto(new URL("../ui/index.html", import.meta.url).href);
  await page.click("#feed-example");
  await page.getByText(/Planting herbs/).waitFor();
  assert.match(await page.innerText("#feed-fetch-scope"), /Studio/);
  await page.fill("#feed-url", "https://example.org/feed.xml");
  assert.deepEqual(await page.evaluate(() => writes), []);
  await page.getByRole("button", {name:"Subscribe", exact:true}).click();
  await page.getByText("No new items", {exact:true}).waitFor();
  await page.evaluate(() => { pause(true); sources[0].last_error = "unavailable"; pause(false); });
  await page.getByText("Source failed", {exact:true}).waitFor();
  assert.deepEqual(await page.evaluate(() => writes), [{method:"POST",path:"/api/v1/sources",
    body:{kind:"rss", name:"example.org", config:{url:"https://example.org/feed.xml"}}}]);
  assert.deepEqual(errors, []);
});
