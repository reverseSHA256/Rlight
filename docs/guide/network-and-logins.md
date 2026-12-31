# Network and logins

[Back to the guide](README.md)

These options work with every command: `fetch`, `scrape`, `mcp`, `serve`, `run` and `agent`.

## Stay logged in

`--storage-dir` keeps cookies and localStorage in a folder. Log in once, for example with the script from [Scripts](scripts.md), then use the same folder again:

```bash
LP_PASSWORD=secret123 rlight run --storage-dir ./session login.js reader
rlight fetch https://quotes.toscrape.com --storage-dir ./session --dump text
```

`--cookie-jar FILE` does the same for cookies only. `--cookies FILE` loads cookies from a JSON or Netscape file. These files are as good as your password, so don't share them.

## Proxy

```bash
rlight fetch https://example.com --proxy http://user:pass@proxy.example:8080
rlight fetch https://example.com --proxy socks5://127.0.0.1:1080
```

## Headers, language and time zone

```bash
rlight fetch https://example.com --header "X-Test: 1" --locale de-DE --timezone Europe/Berlin
```

## Load less

```bash
# leave out pictures and media
rlight fetch https://quotes.toscrape.com --skip-resources image,media --dump text

# block addresses, * is a wildcard
rlight fetch https://quotes.toscrape.com --block-urls "*.css" --dump text
```

`--adblock-lists FILE` takes filter lists in the EasyList format. `--cache-dir DIR` keeps files between runs, so they aren't downloaded again.

## Be polite

```bash
rlight scrape --file urls.txt --obey-robots --host-delay 1s --max-host-connections 2
```

`--obey-robots` skips pages that `robots.txt` disallows. `--host-delay` waits between two pages of the same site.

## Your own network

Pages can't reach addresses like `127.0.0.1` or `192.168.1.1`, so a bad page can't poke around in your network. To load something from your own machine, allow it:

```bash
rlight fetch http://127.0.0.1:8000 --allow-private-network
```

## Certificates

Rlight checks certificates like any browser. If your company uses its own authority, add it with `--ca-file FILE`.
