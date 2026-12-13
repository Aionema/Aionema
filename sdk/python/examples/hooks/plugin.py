"""Edit the current reply without retaining conversation data."""

import math

from aionema_plugin import Context, HookResult, Plugin

plugin = Plugin()


@plugin.hook("filter_history", "trim_history", order=-10)
def trim_history(ctx: Context) -> HookResult:
    positions = tuple(i for i, role in enumerate(ctx.roles) if role == "assistant")
    ratio = min(1.0, max(0.0, ctx.config.number("keep_ratio")))
    keep = math.ceil(len(positions) * ratio)
    return HookResult(omit=positions[:len(positions) - keep])


@plugin.hook("before_plan", "plan_hint")
def plan_hint(ctx: Context) -> str | None:
    if ctx.text.rstrip().endswith(("?", "？")):
        return ctx.config.text("hint")
    return None


@plugin.hook("after_reply", "clean_reply")
def clean_reply(ctx: Context) -> str | None:
    for label in ("Assistant:", "助手："):
        if ctx.text.startswith(label):
            return ctx.text.removeprefix(label).lstrip() or None
    return None


@plugin.hook("before_send", "guard_send", order=10)
def guard_send(ctx: Context) -> HookResult | None:
    muted = ctx.group_id in ctx.config.strings("muted_groups")
    draft = any(term and term in ctx.text for term in ctx.config.strings("blocked_terms"))
    if muted or draft:
        ctx.log("Reply held by guard_send.")
        return HookResult.block()
    return None
