from aionema_plugin import Context, Plugin

plugin = Plugin()


@plugin.command("fieldnote")
def fieldnote(ctx: Context) -> str | None:
    models = ctx.llm.get_available_models()
    if not ctx.text.strip() or not models:
        return None
    result = ctx.llm.generate([
        {"role": "system", "content": "Write one short field note in the original language. Keep only stated facts."},
        {"role": "user", "content": ctx.text},
    ], model=models[0], temperature=0.2, max_tokens=128)
    return result["response"]
