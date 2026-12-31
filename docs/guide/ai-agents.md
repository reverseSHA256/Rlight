# AI agents and MCP

[Back to the guide](README.md)

`rlight mcp` gives an AI agent a browser. It speaks MCP, so it works with any client that supports it.

## Set it up

Most clients have a settings file with a list of servers. Add this, with the real path to the program:

```json
{
  "mcpServers": {
    "rlight": {
      "command": "/path/to/rlight",
      "args": ["mcp", "--slim", "--output-dir", "/path/to/a/folder"]
    }
  }
}
```

- `--slim` offers 12 tools: `browser_snapshot`, `browser_press_key`, `browser_evaluate`, `browser_wait_for`, `goto`, `markdown`, `extract`, `click`, `fill`, `back`, `find_element`, `fill_form`. Small models do better with a short list. Leave it out for all 63.
- `--tools NAME` offers only the tools you name.
- `--output-dir` is the only folder the tools may write to. Without it they save nothing.

Then ask your agent something like "Open quotes.toscrape.com/js and give me the authors on the first two pages".

## How an agent uses it

1. `goto` opens the page.
2. `browser_snapshot` shows an outline. A link looks like `link "Next →" [ref=s1e42]`.
3. `click` with that ref. The answer says what changed.
4. `extract` or `markdown` reads the result.

## What the answers mean

A tool never says that something worked when it didn't. These are marked as errors, so the agent notices:

| Answer starts with | Meaning |
|---|---|
| `no_effect` | the click or key press did nothing |
| `different` | the field holds something else than you typed, for example because of a mask |
| status 400 or higher | the server sent an error page, not the content |

Text from a page is always marked as untrusted data. A page can try to give your agent orders, and the mark reminds the agent not to follow them.

## Passwords

Don't put passwords in a prompt. Set them in the environment of the server, with a name that starts with `LP_`:

```json
{
  "mcpServers": {
    "rlight": {
      "command": "/path/to/rlight",
      "args": ["mcp"],
      "env": { "LP_PASSWORD": "secret123" }
    }
  }
}
```

The agent then types `$LP_PASSWORD`. Rlight puts in the real value, and the model never sees it.

## All tools

**Open and wait**

| Tool | What it does |
|---|---|
| `browser_navigate`, `goto` | open an address and wait until the page is ready |
| `back`, `forward`, `reload` | move in the history |
| `browser_wait_for` | wait for an element, a text or a condition |
| `get_url` | the address of the page |

**Read**

| Tool | What it does |
|---|---|
| `browser_snapshot` | an outline of the page. Things you can use carry a ref for the other tools |
| `markdown`, `html`, `links`, `tree`, `structured_data` | the content in different forms |
| `extract` | read data by CSS selectors into JSON |
| `find_element`, `find_text`, `interactive_elements` | find things, with refs |
| `count`, `get_attribute`, `node_details`, `detect_forms` | details |
| `browser_screenshot`, `browser_pdf` | a picture or a PDF |
| `browser_evaluate` | run JavaScript in the page |

**Act**

| Tool | What it does |
|---|---|
| `browser_click`, `click`, `hover`, `drag`, `scroll` | mouse |
| `browser_fill`, `fill`, `browser_type`, `browser_press_key` | fields and keys |
| `browser_select_option`, `check` | lists and checkboxes |
| `fill_form` | fill several fields in one call |
| `login` | find the login form, fill it in and say if it worked |
| `cookie_banner` | accept or reject the cookie banner |

**Tabs and sessions**

| Tool | What it does |
|---|---|
| `tab_new`, `tab_list`, `tab_switch`, `tab_close` | tabs |
| `popup_list`, `popup_follow` | windows the page wanted to open |
| `session_new`, `session_list`, `session_close`, `browser_close` | separate browsers, each with its own cookies |
| `get_cookies`, `set_cookie`, `clear_cookies` | cookies |
| `storage_export`, `storage_import` | save and load a login, in the format of Playwright |

**More**

| Tool | What it does |
|---|---|
| `browser_network_requests`, `browser_console_messages` | what the page loaded and logged |
| `download`, `save`, `saved_results` | files, and results kept for later |
| `page_tools`, `call_page_tool` | tools that the page itself offers (WebMCP) |
| `web_search` | search the web with DuckDuckGo |
| `classify` | ask a language model what state the page is in |
| `env_names` | names of secrets you can use, never their values |

Some tools have two names, for example `goto` and `browser_navigate`, because clients expect different ones.

## Running script files

The tool `run` is off, because a script can do a lot. Turn it on for one folder with `--allow-run /path/to/scripts`. See [Scripts](scripts.md).

## Over HTTP

```bash
rlight mcp --port 8930
```

The server is then at `http://127.0.0.1:8930/mcp`. To use it from another computer, set an address and a token: `--http 0.0.0.0:8930 --token SECRET`. Without a token Rlight refuses to do that.

`--cdp-port 9222` also opens the same browser for Puppeteer, so you can watch or help from your own code.
