"""Convert distances using the exact length of an international mile."""

from decimal import Decimal

from aionema_plugin import Context, Plugin

plugin = Plugin()
KM_PER_MILE = Decimal("1.609344")


@plugin.tool("convert_distance")
def convert_distance(ctx: Context) -> str:
    value = Decimal(str(ctx.arguments["value"]))
    unit = ctx.arguments["unit"]
    precision = ctx.arguments.get("precision", 2)
    if unit not in ("km", "mi") or not 0 <= precision <= 6:
        return "Use km or mi and 0 to 6 decimal places."
    if unit == "km":
        distance, output_unit = value / KM_PER_MILE, "mi"
    else:
        distance, output_unit = value * KM_PER_MILE, "km"
    suffix = f" {output_unit}" if ctx.arguments.get("show_unit", True) else ""
    return f"{distance:.{precision}f}{suffix}"
