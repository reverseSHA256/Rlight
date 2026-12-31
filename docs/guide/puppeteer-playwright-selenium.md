# Puppeteer, Playwright and Selenium

[Back to the guide](README.md)

`rlight serve` speaks the same protocols as Chrome. Your code stays the same, only the start changes: connect to Rlight instead of launching Chrome.

```bash
rlight serve --port 9222
```

## Puppeteer

```js
// puppeteer.mjs
import puppeteer from 'puppeteer-core';

const browser = await puppeteer.connect({ browserURL: 'http://127.0.0.1:9222' });
const page = await browser.newPage();
await page.goto('https://quotes.toscrape.com/login');
await page.type('#username', 'reader');
await page.type('#password', 'secret');
await Promise.all([page.waitForNavigation(), page.click('input[type=submit]')]);
console.log(await page.$eval('a[href="/logout"]', a => a.textContent));
await browser.disconnect();
```

## Playwright

```js
// playwright.mjs
import { chromium } from 'playwright-core';

const browser = await chromium.connectOverCDP('http://127.0.0.1:9222');
const page = await browser.newPage();
await page.goto('https://quotes.toscrape.com/js/');
await page.getByRole('link', { name: 'Next' }).click();
await page.waitForURL('**/page/2/');
console.log(await page.locator('.quote .author').allTextContents());
await browser.close();
```

## Selenium

```js
// selenium.mjs
import { Builder, By, Capabilities } from 'selenium-webdriver';

const driver = await new Builder()
  .usingServer('http://127.0.0.1:9222')
  .withCapabilities(new Capabilities({ browserName: 'chrome' }))
  .build();
await driver.get('https://quotes.toscrape.com/js/');
console.log((await driver.findElements(By.css('.quote'))).length);
await driver.quit();
```

Frames, alert boxes and file uploads don't work through Selenium yet. They do with Puppeteer.

## Options of the server

| Option | What it does |
|---|---|
| `--port 0 --ready-file FILE` | takes a free port and writes it to the file. Good for tests |
| `--host 0.0.0.0 --token SECRET` | listens for other computers. Rlight refuses to do that without a token |
| `--allow-file-access` | lets clients put files of this computer into upload fields |
| `--allow-origin ORIGIN` | lets a web page connect. Without it web pages are refused |
| `--max-connections N` | limits how many clients can connect |

You can also set the token as `RLIGHT_CDP_TOKEN`, so it doesn't show up in the process list. Anyone who can connect controls the browser, so keep it secret.
