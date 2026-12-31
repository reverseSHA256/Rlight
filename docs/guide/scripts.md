# Scripts

[Back to the guide](README.md)

A script is plain JavaScript that runs outside the page. You don't need Node. `await` works everywhere, and what you return is printed as JSON.

```js
// login.js
const page = new Page();
await page.goto('https://quotes.toscrape.com/login');
await page.fill('#username', args[0]);
await page.fill('#password', '$LP_PASSWORD');
await page.click('input[type=submit]');
await page.waitForSelector('a[href="/logout"]');
return await page.url();
```

```bash
LP_PASSWORD=secret123 rlight run login.js reader
```

Words after the file name are in `args`. `$LP_PASSWORD` stands for the environment variable, so the password is never in the script. This works for every name that starts with `LP_`.

## Going through several pages

```js
// pages.js
const page = new Page();
const all = [];
await page.goto('https://quotes.toscrape.com/js/');
for (let n = 1; n <= Number(args[0] ?? 2); n++) {
  const { quotes } = await page.extract({
    quotes: [{ selector: '.quote', fields: { text: '.text', author: '.author' } }],
  });
  all.push(...quotes);
  if (!await page.evaluate(() => !!document.querySelector('.next a'))) break;
  await page.click('.next a');
  await page.waitForSelector('.quote');
}
return all;
```

```bash
rlight run pages.js 3
```

## Reading data with `extract`

| You write | You get |
|---|---|
| `'h1'` | the text of the first match |
| `'a@href'` | an attribute of the first match |
| `['li']` | the text of all matches |
| `[{ selector: '.quote', fields: { author: '.author' } }]` | a list of objects |

## What a page can do

| Call | What it does |
|---|---|
| `goto(url)`, `reload()`, `back()`, `forward()` | move around. `goto` takes `{ waitUntil, waitFor, timeout }` |
| `click(t)`, `hover(t)`, `drag(from, to)`, `scroll(dx, dy)` | mouse |
| `fill(t, value)`, `type(t, text)`, `press(t, key)` | keyboard and fields |
| `select(t, value)`, `check(t)`, `uncheck(t)` | lists and checkboxes |
| `waitForSelector(css)`, `waitForFunction(fn)`, `waitForTimeout(ms)` | waiting |
| `extract(schema)`, `evaluate(fn)` | read data, or run code in the page |
| `markdown()`, `text()`, `html()`, `links()`, `tree()`, `structuredData()` | the content |
| `cookies()`, `setCookie(c)`, `clearCookies()` | cookies |
| `cookieBanner('accept')` or `cookieBanner('reject')` | answers the cookie banner |
| `screenshot(file)`, `download(url, file)` | files |
| `url()`, `title()`, `close()` | the rest |

`t` is a CSS selector, a node id from `tree()`, or a point like `{ x: 10, y: 20 }`. All calls need `await`.

`fill` and `type` tell you what the field holds afterwards. If a mask or a length limit changed your text, `matches` is `false`.

Every `new Page()` is a tab of its own. Tabs share their cookies. `console.log` goes to the normal output and `console.error` to the error output. A script may run for 2 minutes, `--timeout 10m` changes that.
