"""Render a small desktop example from the actual BubbleColor palette."""

from functools import lru_cache
from io import BytesIO
from pathlib import Path

from PIL import Image, ImageColor, ImageDraw, ImageFilter, ImageFont, ImageOps


SIZE = (768, 432)


def rgb(color):
    return ImageColor.getrgb(color)


@lru_cache(maxsize=6)
def wallpaper(path, mode, color, modified):
    """Cache by file modification time so replacing an image updates the preview."""
    canvas = Image.new("RGB", SIZE, color)
    if path is None:
        return canvas
    try:
        with Image.open(path) as image:
            if image.width * image.height > 64_000_000:
                return canvas
            image = image.convert("RGB")
            if mode == "fill":
                return ImageOps.fit(image, SIZE, Image.Resampling.LANCZOS)
            if mode == "stretch":
                return image.resize(SIZE, Image.Resampling.LANCZOS)
            if mode == "fit":
                image = ImageOps.contain(image, SIZE, Image.Resampling.LANCZOS)
            if mode == "tile":
                image = image.crop((0, 0, min(image.width, SIZE[0]), min(image.height, SIZE[1])))
                for y in range(0, SIZE[1], image.height):
                    for x in range(0, SIZE[0], image.width):
                        canvas.paste(image, (x, y))
            else:
                canvas.paste(image, ((SIZE[0] - image.width) // 2, (SIZE[1] - image.height) // 2))
    except (OSError, ValueError, Image.DecompressionBombError):
        return canvas
    return canvas


@lru_cache(maxsize=8)
def font(size, bold=False):
    family = "DejaVuSans-Bold.ttf" if bold else "DejaVuSans.ttf"
    try:
        return ImageFont.truetype(family, size)
    except OSError:
        return ImageFont.load_default()


def motion_frame(palette, transform):
    width, height = 576, 325
    scene = Image.new("RGB", (width, height), palette["background"])
    frame = Image.new("RGBA", (284, 158))
    draw = ImageDraw.Draw(frame)
    surface, accent, foreground = (palette[key] for key in ("glass", "accent", "glass_text"))
    draw.rounded_rectangle((1, 1, 282, 156), radius=14, fill=surface, outline=accent, width=2)
    draw.line((2, 37, 282, 37), fill=accent, width=1)
    draw.text((16, 10), "Fenêtre BubbleWM", font=font(13, True), fill=foreground)
    for index, length in enumerate((188, 136, 164)):
        y = 62 + 22 * index
        draw.rounded_rectangle((18, y, 18 + length, y + 5), 3, fill=foreground)
    scale, alpha, x, y = transform
    offset_scale = .72
    size = tuple(max(1, round(axis * scale)) for axis in frame.size)
    frame = frame.resize(size, Image.Resampling.BILINEAR)
    if alpha < 1:
        frame.putalpha(frame.getchannel("A").point(lambda value: round(value * max(0, alpha))))
    position = (round((width - frame.width) / 2 + x * offset_scale),
                round((height - frame.height) / 2 + y * offset_scale))
    scene.paste(frame, position, frame)
    return scene.tobytes()


def render(settings, palette):
    choice, effects = settings["wallpaper"], settings["effects"]
    path = Path(choice["path"]) if choice["enabled"] else None
    try:
        modified = path.stat().st_mtime_ns if path is not None else 0
    except OSError:
        modified = 0
    scene = wallpaper(path, choice["mode"], choice["color"], modified).copy()
    accent, outline, glass, accent_text, glass_text, highlight = (
        rgb(palette[key]) for key in ("accent", "glass_border", "glass",
                                     "accent_text", "glass_text", "glass_highlight"))
    effects_on = effects["enabled"]

    def silhouette(bounds, radius):
        mask = Image.new("L", SIZE)
        ImageDraw.Draw(mask).rounded_rectangle(bounds, radius, fill=255)
        return mask

    def panel(bounds, radius, opacity, focused=False, window=False):
        mask = silhouette(bounds, radius)
        if effects_on and effects["shadows"] and window:
            x, y, right, bottom = bounds
            shadow = silhouette((x, y + 9, right, bottom + 9), radius)
            shadow = shadow.filter(ImageFilter.GaussianBlur(10)).point(lambda value: value // 2)
            scene.paste((0, 0, 0), mask=shadow)
        if effects_on and effects["glow"] and focused:
            halo = mask.filter(ImageFilter.GaussianBlur(7)).point(lambda value: value // 2)
            scene.paste(accent, mask=halo)
        if effects_on and effects["blur"] and effects["blur_strength"] > 0:
            blurred = scene.filter(ImageFilter.GaussianBlur(effects["blur_strength"]))
            scene.paste(blurred, mask=mask)
        opacity = opacity if effects_on and effects["transparency"] else 1.0
        scene.paste(glass, mask=mask.point(lambda value: round(value * opacity)))
        ImageDraw.Draw(scene).rounded_rectangle(bounds, radius, outline=accent if focused else outline)
        left, top, right, _ = bounds
        light = tuple((channel * 5 + glow) // 6 for channel, glow in zip(glass, highlight))
        ImageDraw.Draw(scene).line((left + radius, top + 1, right - radius, top + 1), fill=light)

    panel((20, 18, 747, 57), 15, effects["bar_opacity"])
    draw = ImageDraw.Draw(scene)
    draw.ellipse((37, 32, 46, 41), fill=accent)
    draw.text((55, 30), "BubbleWM", font=font(14, True), fill=glass_text)
    for index in range(4):
        x = 153 + index * 29
        if index == 0:
            draw.rounded_rectangle((x, 26, x + 25, 49), 7, fill=accent)
        draw.text((x + 9, 30), str(index + 1), font=font(12), fill=accent_text if index == 0 else glass_text)
    draw.text((696, 30), "12:45", font=font(13), fill=glass_text)

    panel((223, 114, 647, 340), 16, effects["bar_opacity"], window=True)
    draw = ImageDraw.Draw(scene)
    draw.text((245, 130), "Fenêtre inactive", font=font(14), fill=glass_text)
    panel((112, 160, 553, 370), 16, effects["bar_opacity"], focused=True, window=True)
    draw = ImageDraw.Draw(scene)
    draw.text((136, 178), "Fenêtre active", font=font(14, True), fill=glass_text)
    for x in (491, 507, 523):
        draw.ellipse((x, 180, x + 7, 187), fill=accent if x == 523 else outline)
    draw.line((125, 207, 540, 207), fill=outline)
    draw.text((138, 229), "Contraste du texte", font=font(20, True), fill=glass_text)
    draw.text((138, 263), "Surface, contour et couleur d’accent", font=font(14), fill=glass_text)
    draw.rounded_rectangle((138, 305, 269, 340), 9, fill=accent)
    draw.text((155, 313), "Bouton actif", font=font(14, True), fill=accent_text)

    data = BytesIO()
    scene.save(data, format="PNG")
    return data.getvalue()
