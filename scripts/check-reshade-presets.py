"""Offline regression for original local ReShade preset resources.

No game launch, shader execution, installation, or access to a user's preset.
The known qUINT keys below are the subset already used by the app's original
Cinema/Ultra definitions; this verifies INI structure and compatibility at
the configuration level, not actual GPU shader compilation.
"""
from pathlib import Path
import configparser
import math

ROOT = Path(__file__).resolve().parents[1]
PRESETS = ROOT / "core" / "src" / "rec" / "presets"
IDS = ("ice", "amber", "arena")
TECHNIQUES = {
    "Lightroom@qUINT_lightroom.fx": {
        "LIGHTROOM_GLOBAL_" + field for field in (
            "EXPOSURE", "GAMMA", "BLACKS_CURVE", "SHADOWS_CURVE", "MIDTONES_CURVE",
            "HIGHLIGHTS_CURVE", "WHITES_CURVE", "CONTRAST", "SATURATION",
            "VIBRANCE", "TEMPERATURE", "TINT"
        )
    } | {
        "LIGHTROOM_ENABLE_VIGNETTE", "LIGHTROOM_VIGNETTE_SHOW_RADII",
        "LIGHTROOM_VIGNETTE_OFFS", "LIGHTROOM_VIGNETTE_RADIUS_INNER",
        "LIGHTROOM_VIGNETTE_RADIUS_OUTER", "LIGHTROOM_VIGNETTE_AMOUNT",
        "LIGHTROOM_VIGNETTE_CURVE"
    },
    "Bloom@qUINT_bloom.fx": {
        "BLOOM_" + field for field in (
            "INTENSITY", "CURVE", "SAT", "DIRT", "ADAPT_STRENGTH",
            "ADAPT_EXPOSURE", "ADAPT_SPEED", "ADAPT_MODE", "TONEMAP_COMPRESSION"
        )
    } | {"BLOOM_LAYER_MULT_" + str(i) for i in range(1, 8)},
    "DELC_Sharpen@qUINT_sharp.fx": {"SHARP_STRENGTH", "DEPTH_MASK_ENABLE", "RMS_MASK_ENABLE"}
}

def load(preset_id):
    path = PRESETS / (preset_id + ".ini")
    raw = path.read_bytes()
    assert not raw.startswith(b"\xef\xbb\xbf"), path
    text = raw.decode("utf-8")
    config = configparser.ConfigParser(interpolation=None, strict=True)
    config.optionxform = str
    config.read_string("[Preset]\n" + text)
    header = config["Preset"]
    assert set(header) == {"Techniques", "TechniqueSorting"}, path
    techniques = header["Techniques"].split(",")
    assert len(techniques) == len(set(techniques)), path
    assert header["TechniqueSorting"].split(",") == techniques, path
    assert techniques and set(techniques) <= TECHNIQUES.keys(), path
    assert set(config.sections()) == {"Preset"} | {t.split("@", 1)[1] for t in techniques}, path
    for technique in techniques:
        shader = config[technique.split("@", 1)[1]]
        assert set(shader) == TECHNIQUES[technique], (path, technique)
        for option, setting in shader.items():
            values = [float(v) for v in setting.split(",")]
            assert values and all(math.isfinite(v) for v in values), (path, option)
            if option != "LIGHTROOM_VIGNETTE_OFFS":
                assert len(values) == 1, (path, option)
            else:
                assert len(values) == 2, (path, option)
    grade = config["qUINT_lightroom.fx"]
    assert -0.15 <= grade.getfloat("LIGHTROOM_GLOBAL_EXPOSURE") <= 0.15
    assert 0.0 <= grade.getfloat("LIGHTROOM_GLOBAL_CONTRAST") <= 0.25
    assert -0.2 <= grade.getfloat("LIGHTROOM_GLOBAL_TEMPERATURE") <= 0.2
    assert 0.0 <= grade.getfloat("LIGHTROOM_VIGNETTE_AMOUNT") <= 0.18
    assert grade.getint("LIGHTROOM_VIGNETTE_SHOW_RADII") == 0
    if "qUINT_bloom.fx" in config:
        bloom = config["qUINT_bloom.fx"]
        assert bloom.getfloat("BLOOM_INTENSITY") <= 0.3 and bloom.getfloat("BLOOM_DIRT") == 0
    if "qUINT_sharp.fx" in config:
        sharp = config["qUINT_sharp.fx"]
        assert sharp.getfloat("SHARP_STRENGTH") <= 0.4 and sharp.getint("DEPTH_MASK_ENABLE") == 0
    return config

def main():
    ice, amber, arena = [load(preset) for preset in IDS]
    gradings = [x["qUINT_lightroom.fx"] for x in (ice, amber, arena)]
    assert gradings[0].getfloat("LIGHTROOM_GLOBAL_TEMPERATURE") < -0.08
    assert gradings[1].getfloat("LIGHTROOM_GLOBAL_TEMPERATURE") > 0.08
    assert abs(gradings[2].getfloat("LIGHTROOM_GLOBAL_TEMPERATURE")) < 0.04
    assert gradings[2].getfloat("LIGHTROOM_GLOBAL_CONTRAST") > gradings[0].getfloat("LIGHTROOM_GLOBAL_CONTRAST")
    assert gradings[2].getfloat("LIGHTROOM_GLOBAL_VIBRANCE") > gradings[0].getfloat("LIGHTROOM_GLOBAL_VIBRANCE")
    assert "qUINT_bloom.fx" in amber and "qUINT_bloom.fx" not in ice and "qUINT_bloom.fx" not in arena
    assert "qUINT_sharp.fx" not in amber
    assert ice["qUINT_sharp.fx"].getfloat("SHARP_STRENGTH") < arena["qUINT_sharp.fx"].getfloat("SHARP_STRENGTH")
    print("PASS: three distinct original INI presets; known qUINT sections and keys, finite restrained values, color-only effects.")

if __name__ == "__main__":
    main()

