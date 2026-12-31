# The agent

[Back to the guide](README.md)

`rlight agent` lets a language model use the browser. You say what you want, and it opens pages, clicks and reads.

```bash
rlight agent --task "Which author has the most quotes on https://quotes.toscrape.com?"
```

It needs a model. Rlight takes the first one it finds:

- **Your own API key** in the environment, such as `OPENAI_API_KEY`, `GEMINI_API_KEY` or `MISTRAL_API_KEY`. The provider charges you for it.
- **A local model.** Rlight finds a running Ollama or llama.cpp by itself. For any other server that speaks the OpenAI protocol, use `--base-url http://localhost:8000/v1 --model NAME`.

`rlight agent --list-models` shows what your provider offers.

## Turn a task into a script

A model costs time and money on every run. Let it find the way once, then replay the steps without a model:

```bash
rlight agent --task "Get the titles of the first ten books on https://books.toscrape.com" --save books.js
rlight run books.js
```

## Use it by hand

Without a task you get a prompt. Text goes to the model, commands start with a slash. With `--no-llm` you can use the commands without any model, which is handy to try out a page:

```text
$ rlight agent --no-llm
/goto https://quotes.toscrape.com/js/
/click .next a
/extract {"authors": [".author"]}
/save steps.js
```

`/help` lists all commands.

## Good to know

- `--max-steps` and `--timeout` stop a task that goes nowhere. The defaults are 40 steps and 10 minutes.
- `--attach FILE` sends a text file, a picture or a PDF along.
- `--trace FILE` writes down everything the model said and did.
- Keep passwords away from the model: set `LP_PASSWORD=...` and write `$LP_PASSWORD` in the task, in single quotes so your shell leaves it alone. The model only sees the name. Values shorter than 4 characters are not hidden when a page shows them.
