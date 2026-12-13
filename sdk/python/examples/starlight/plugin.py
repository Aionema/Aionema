"""Starlight keeps a counter in the current room and never stores names."""

from aionema_plugin import Context, Plugin

plugin = Plugin()


@plugin.command("starlight")
def greet(ctx: Context) -> str:
    count = int(ctx.storage.get("count", "0")) + ctx.config.integer("step")
    ctx.storage["count"] = str(count)
    ctx.log("Star count updated.")
    name = ctx.text.strip()[:64] or "朋友"
    suffix = f" ✦ {count}" if ctx.config.boolean("show_count") else ""
    return f"{ctx.config.text('greeting')}，{name}！{suffix}"


@plugin.tool("count")
def count_stars(ctx: Context) -> str:
    return ctx.storage.get("count", "0")


@plugin.event("observe")
def on_observation(ctx: Context) -> None:
    ctx.log("Chat observation received.")
