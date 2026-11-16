import io

from PIL import Image


def scaled_jpeg(png: bytes, scale: float) -> bytes:
    # At one pixel per point, positions in the image are the coordinates tap_point expects.
    image = Image.open(io.BytesIO(png)).convert("RGB")
    size = (round(image.width / scale), round(image.height / scale))
    output = io.BytesIO()
    image.resize(size, Image.Resampling.LANCZOS).save(output, "JPEG", quality=85)
    return output.getvalue()
