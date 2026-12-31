# When something goes wrong

[Back to the guide](README.md)

## The page is empty, or something is missing

Look at what the page itself complains about:

```bash
rlight fetch https://quotes.toscrape.com/js/ --log-level warn --dump text
```

`warn` shows script errors and failed requests. `debug` shows every request.

- If the content comes late, wait for it: `--wait-for .price`.
- If it's inside a frame, add `--with-frames`.
- If it only comes when you scroll, use a [script](scripts.md) with `page.scroll(0, 2000)`.

## It takes long

Some pages have timers that run for seconds after everything is there. Rlight waits for them, up to 15 seconds, because they may still bring content. If you don't need that, use `--settle-limit 0ms`.

## "This is a bot challenge page"

The site sent a check instead of the page. Rlight doesn't solve those. Ask the site for an API, or for permission.

## "Address blocked by network policy"

The address is in a private network. See [Your own network](network-and-logins.md#your-own-network).

## Exit code 22

The server answered with an error such as 404 or 403. The page is printed anyway. `--allow-http-error` turns the message off.

## Letters in pictures and PDF files are boxes

The system has no fonts. On Debian or Ubuntu, `apt install fonts-dejavu-core` helps. Or point to your own with `--font-dir`.

## Still wrong?

Please [open an issue](https://github.com/reverseSHA256/Rlight/issues) with the address, the command you used and what you expected to see. Leave out passwords and cookies.
