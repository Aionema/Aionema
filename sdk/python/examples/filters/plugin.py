"""Filter the current candidate lists. The host owns the original observations."""

from aionema_plugin import Context, HookResult, Plugin

plugin = Plugin()


@plugin.hook("filter_recall", "hide_labels")
def hide_labels(ctx: Context) -> HookResult:
    hidden = {term.strip().casefold() for term in ctx.config.strings("hidden_labels")}
    return HookResult(omit=tuple(i for i, item in enumerate(ctx.candidates)
                                 if item.label.casefold() in hidden))


@plugin.hook("filter_learning", "skip_tentative")
def skip_tentative(ctx: Context) -> HookResult:
    markers = [term.strip().casefold() for term in ctx.config.strings("tentative_terms")
               if term.strip()]
    return HookResult(omit=tuple(i for i, item in enumerate(ctx.candidates)
                                 if any(word in item.detail.casefold() for word in markers)))
