# Rlight guide

Start with the page that fits what you want to do.

| You want to | Read |
|---|---|
| get the content of pages from the terminal | [Command line](command-line.md) |
| give an AI agent a browser | [AI agents and MCP](ai-agents.md) |
| use code you already have for Chrome | [Puppeteer, Playwright and Selenium](puppeteer-playwright-selenium.md) |
| automate a few steps without Node or Python | [Scripts](scripts.md) |
| tell a language model what to do, in plain words | [The agent](agent.md) |
| use a proxy, stay logged in, block things, be polite to a site | [Network and logins](network-and-logins.md) |
| find out why a page comes out wrong | [When something goes wrong](when-something-goes-wrong.md) |

The examples use practice sites that are made for this, so you can run them as they are.

Every command explains itself: `rlight help` lists the commands and `rlight help fetch` lists the options of one. Every option can also be set in the environment, for example `RLIGHT_TIMEOUT=60` for `--timeout 60`.
