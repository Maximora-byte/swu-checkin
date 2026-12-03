"""Extract local ddddocr runtime assets and generate deterministic clean/noisy OCR parity cases."""

from __future__ import annotations

import argparse
import json
import os
import random
import shutil
import sys
from io import BytesIO
from pathlib import Path

import ddddocr
import onnxruntime
from PIL import Image, ImageDraw, ImageFont

ALPHABET = "23456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnpqrstuvwxyz"
SEED = 20261203


def _platform_ort_name() -> str:
    if sys.platform == "win32":
        return "onnxruntime.dll"
    if sys.platform == "darwin":
        return "libonnxruntime.dylib"
    return "libonnxruntime.so"


def _find_python_ort_library() -> Path | None:
    capi_dir = Path(onnxruntime.__file__).resolve().parent / "capi"
    if sys.platform == "win32":
        candidate = capi_dir / "onnxruntime.dll"
        return candidate if candidate.is_file() else None
    if sys.platform == "darwin":
        exact = capi_dir / "libonnxruntime.dylib"
        if exact.is_file():
            return exact
        matches = sorted(p for p in capi_dir.glob("libonnxruntime*.dylib") if p.is_file())
        return matches[0] if matches else None
    exact = capi_dir / "libonnxruntime.so"
    if exact.is_file():
        return exact
    matches = sorted(p for p in capi_dir.glob("libonnxruntime.so*") if p.is_file())
    return matches[0] if matches else None


def _resolve_manifest_ort_path(manifest_path: Path) -> Path | None:
    try:
        manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError):
        return None
    libraries = manifest.get("libraries")
    if not isinstance(libraries, dict):
        return None
    target_key = {
        "win32": "win-x64",
        "darwin": "osx-arm64" if os.uname().machine == "arm64" else "osx-x64",
        "linux": "linux-arm64" if os.uname().machine in {"aarch64", "arm64"} else "linux-x64",
    }.get(sys.platform)
    if target_key is None or target_key not in libraries:
        return None
    entry = libraries[target_key]
    if not isinstance(entry, dict) or not isinstance(entry.get("path"), str):
        return None
    candidate = manifest_path.resolve().parent / Path(entry["path"]).name
    return candidate if candidate.is_file() else None


def _copy_ort_library(out_dir: Path, ort_dylib: Path | None, manifest: Path | None) -> Path:
    dest = out_dir / _platform_ort_name()
    candidates: list[Path] = []
    if ort_dylib is not None:
        candidates.append(ort_dylib)
    else:
        py_ort = _find_python_ort_library()
        if py_ort is not None:
            candidates.append(py_ort)
        env_ort = os.environ.get("ORT_DYLIB_PATH")
        if env_ort:
            candidates.append(Path(env_ort))
        if manifest is not None:
            manifest_ort = _resolve_manifest_ort_path(manifest)
            if manifest_ort is not None:
                candidates.append(manifest_ort)

    last_error: OSError | None = None
    for src in candidates:
        if not src.is_file():
            continue
        try:
            shutil.copyfile(src, dest)
            return dest
        except OSError as exc:
            last_error = exc
    if last_error is not None:
        raise RuntimeError(f"failed to copy ONNX Runtime library: {last_error}") from last_error
    raise FileNotFoundError("could not locate an ONNX Runtime library from --ort-dylib, python env, or manifest")


def _load_font(size: int) -> ImageFont.ImageFont | ImageFont.FreeTypeFont:
    return ImageFont.load_default(size=size)


def _draw_captcha_text(
    rng: random.Random,
    width: int,
    height: int,
    text: str,
    bg_color: tuple[int, int, int] | tuple[int, int, int, int],
    fg_palette: list[tuple[int, int, int]],
    *,
    rgba: bool = False,
    noisy: bool = False,
) -> Image.Image:
    mode = "RGBA" if rgba else "RGB"
    image = Image.new(mode, (width, height), bg_color)
    draw = ImageDraw.Draw(image)

    font_size = max(18, min(42, int(height * 0.68)))
    font = _load_font(font_size)
    step = (width - 16) / max(len(text), 1)

    for idx, ch in enumerate(text):
        x = int(8 + idx * step + (rng.randint(-2, 2) if noisy else 0))
        y = max(1, (height - font_size) // 2 + (rng.randint(-4, 4) if noisy else 0))
        color = fg_palette[idx % len(fg_palette)]
        fill: tuple[int, ...] = (*color, 255) if rgba else color

        if noisy:
            glyph_box = (max(24, int(step) + 12), height)
            glyph = Image.new("RGBA", glyph_box, (0, 0, 0, 0))
            glyph_draw = ImageDraw.Draw(glyph)
            glyph_draw.text((4, max(0, (height - font_size) // 2)), ch, fill=(*color, 255), font=font)
            angle = rng.uniform(-12.0, 12.0)
            rotated = glyph.rotate(angle, resample=Image.Resampling.BILINEAR, expand=False)
            if rgba:
                image.alpha_composite(rotated, (max(0, x - 2), max(0, y - (height - font_size) // 2)))
            else:
                image.paste(rotated, (max(0, x - 2), max(0, y - (height - font_size) // 2)), rotated)
        else:
            draw.text((x, y), ch, fill=fill, font=font)

    if noisy:
        for _ in range(rng.randint(3, 7)):
            p0 = (rng.randint(0, width - 1), rng.randint(0, height - 1))
            p1 = (rng.randint(0, width - 1), rng.randint(0, height - 1))
            line_rgb = (rng.randint(20, 180), rng.randint(20, 180), rng.randint(20, 180))
            line_fill: tuple[int, ...] = (*line_rgb, rng.randint(150, 255)) if rgba else line_rgb
            draw.line([p0, p1], fill=line_fill, width=rng.randint(1, 2))

        pixels = image.load()
        assert pixels is not None
        num_dots = max(25, (width * height) // 35)
        for _ in range(num_dots):
            px = rng.randint(0, width - 1)
            py = rng.randint(0, height - 1)
            if rng.random() < 0.5:
                dot = (rng.randint(0, 45), rng.randint(0, 45), rng.randint(0, 45))
            else:
                dot = (rng.randint(210, 255), rng.randint(210, 255), rng.randint(210, 255))
            pixels[px, py] = (*dot, 255) if rgba else dot

    return image


def _encode_image(image: Image.Image, fmt: str) -> bytes:
    buf = BytesIO()
    if fmt == "JPEG":
        image.save(buf, format="JPEG", quality=92)
    elif fmt == "WEBP":
        image.save(buf, format="WEBP", lossless=True)
    else:
        image.save(buf, format=fmt)
    return buf.getvalue()


def _generate_cases(
    images_dir: Path,
    ocr: ddddocr.DdddOcr,
) -> dict[str, object]:
    rng = random.Random(SEED)
    images_dir.mkdir(parents=True, exist_ok=True)

    clean_sizes = [
        (120, 40),
        (140, 50),
        (160, 64),
        (180, 72),
        (110, 38),
        (200, 80),
    ]
    clean_cases: list[dict[str, object]] = []
    for idx in range(24):
        w, h = clean_sizes[idx % len(clean_sizes)]
        code = "".join(rng.choice(ALPHABET) for _ in range(4))
        bg = (248 - (idx % 3) * 4, 248 - (idx % 5) * 3, 250)
        fg = [(18 + (idx * 7) % 40, 24 + (idx * 11) % 45, 35 + (idx * 13) % 50)]
        img = _draw_captcha_text(rng, w, h, code, bg, fg, rgba=False, noisy=False)
        if idx % 6 == 5:
            img = img.convert("L")
        filename = f"clean_{idx:02d}.png"
        raw = _encode_image(img, "PNG")
        (images_dir / filename).write_bytes(raw)
        pred = ocr.classification(raw)
        clean_cases.append(
            {
                "id": f"clean_{idx:02d}",
                "path": f"images/{filename}",
                "mode": img.mode,
                "format": "PNG",
                "width": w,
                "height": h,
                "expected": pred,
            }
        )

    noisy_specs: list[tuple[str, str, int, int, bool]] = []
    modes_cycle = ["RGB", "RGBA", "P", "L"]
    sizes_cycle = [
        (128, 42),
        (150, 52),
        (172, 64),
        (196, 84),
        (104, 34),
        (220, 76),
        (136, 48),
        (164, 92),
    ]
    for idx in range(50):
        mode = modes_cycle[idx % len(modes_cycle)]
        w, h = sizes_cycle[idx % len(sizes_cycle)]
        if mode == "RGBA":
            fmt = ("PNG", "WEBP")[idx % 2]
            transparent_bg = (idx % 3) == 0
        elif mode == "P":
            fmt = ("PNG", "GIF")[idx % 2]
            transparent_bg = False
        elif mode == "L":
            fmt = ("PNG", "JPEG", "BMP")[idx % 3]
            transparent_bg = False
        else:
            fmt = ("PNG", "JPEG", "BMP", "WEBP")[idx % 4]
            transparent_bg = False
        noisy_specs.append((mode, fmt, w, h, transparent_bg))

    ext_map = {"PNG": "png", "JPEG": "jpg", "GIF": "gif", "BMP": "bmp", "WEBP": "webp"}
    noisy_cases: list[dict[str, object]] = []
    for idx, (mode, fmt, w, h, transparent_bg) in enumerate(noisy_specs):
        length = 4 if idx % 5 != 0 else 5
        code = "".join(rng.choice(ALPHABET) for _ in range(length))
        if mode == "RGBA":
            bg: tuple[int, int, int] | tuple[int, int, int, int] = (
                (235, 240, 245, 0) if transparent_bg else (225 + (idx % 20), 230, 235, 220)
            )
            fg = [
                (20 + (idx * 17) % 120, 30, 140),
                (140, 25 + (idx * 13) % 110, 35),
                (30, 120, 40 + (idx * 19) % 110),
                (80, 40, 90),
            ]
            img = _draw_captcha_text(rng, w, h, code, bg, fg, rgba=True, noisy=True)
        else:
            bg_rgb = (
                220 + rng.randint(0, 30),
                220 + rng.randint(0, 30),
                220 + rng.randint(0, 30),
            )
            fg = [(rng.randint(10, 120), rng.randint(10, 120), rng.randint(10, 120)) for _ in range(length)]
            img = _draw_captcha_text(rng, w, h, code, bg_rgb, fg, rgba=False, noisy=True)
            if mode == "P":
                img = img.convert("P", palette=Image.Palette.ADAPTIVE, colors=64)
            elif mode == "L":
                img = img.convert("L")

        filename = f"noisy_{idx:02d}.{ext_map[fmt]}"
        raw = _encode_image(img, fmt)
        (images_dir / filename).write_bytes(raw)
        pred = ocr.classification(raw)
        noisy_cases.append(
            {
                "id": f"noisy_{idx:02d}",
                "path": f"images/{filename}",
                "mode": img.mode,
                "format": fmt,
                "width": w,
                "height": h,
                "expected": pred,
            }
        )

    return {"schema_version": 1, "clean": clean_cases, "noisy": noisy_cases}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out-dir", type=Path, required=True)
    parser.add_argument("--ort-dylib", type=Path, default=None)
    parser.add_argument("--manifest", type=Path, default=None)
    args = parser.parse_args()

    out_dir = args.out_dir.resolve()
    out_dir.mkdir(parents=True, exist_ok=True)

    src_model = Path(ddddocr.__file__).resolve().parent / "common_old.onnx"
    if not src_model.is_file():
        raise FileNotFoundError(f"missing ddddocr common_old.onnx at {src_model}")
    shutil.copyfile(src_model, out_dir / "common_old.onnx")

    ocr = ddddocr.DdddOcr(show_ad=False, old=True, use_gpu=False)
    charset = ocr.get_charset()
    if len(charset) != 8210:
        raise RuntimeError(f"unexpected charset length {len(charset)}, expected 8210")
    (out_dir / "charset.json").write_text(
        json.dumps(charset, ensure_ascii=False) + "\n",
        encoding="utf-8",
        newline="\n",
    )

    ort_path = _copy_ort_library(out_dir, args.ort_dylib, args.manifest)
    cases = _generate_cases(out_dir / "images", ocr)
    (out_dir / "cases.json").write_text(
        json.dumps(cases, ensure_ascii=False, indent=2) + "\n",
        encoding="utf-8",
        newline="\n",
    )
    print(
        json.dumps(
            {
                "out_dir": str(out_dir),
                "ort_library": ort_path.name,
                "clean_count": len(cases["clean"]),
                "noisy_count": len(cases["noisy"]),
            },
            ensure_ascii=False,
        )
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
