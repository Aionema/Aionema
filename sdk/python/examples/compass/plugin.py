"""A simple command with a local, versioned dependency."""

from aionema_example_bearing import direction
from aionema_plugin import Context, Plugin

plugin = Plugin()


@plugin.command("compass")
def compass(ctx: Context) -> str:
    try:
        return direction(int(ctx.text.strip()) % 360)
    except ValueError:
        return "Try /compass 45"
