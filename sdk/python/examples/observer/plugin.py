"""Preview event metadata without logging message content or identifiers."""

from aionema_plugin import Context, Plugin

plugin = Plugin()


@plugin.event("watch", on="message_observed")
def watch(ctx: Context) -> None:
    size = len(ctx.text.encode("utf-8"))
    ctx.log(f"Observed {ctx.event.audience} message ({size} bytes).")


@plugin.event("receipt", on="delivery_recorded")
def receipt(ctx: Context) -> None:
    ctx.log(f"Delivery status on {ctx.event.platform} is {ctx.event.status}.")
