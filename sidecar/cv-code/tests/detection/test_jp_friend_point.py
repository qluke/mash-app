"""Japanese 100-pull controls, including real 10-pull lookalike and JPEG stream tests."""

# Fixtures preserve the real control regions at their original coordinates.
# Unrelated account, inventory and artwork regions are blank.
import cv2
import pytest
from mash_cv.detection.elements import _find_element_by_name
from ..paths import SCREENSHOTS, SERVERS


@pytest.fixture
def probe(cv_session):
    root = SERVERS / "jp"
    assert cv_session.store.load_templates(str(root / "templates"))["ok"]
    assert cv_session.settings.load_config(str(root / "cv.json"))["ok"]

    def match(img, key):
        return _find_element_by_name(
            cv_session.ocr_service, cv_session.settings, cv_session.store, img, "FriendPointSummon", key
        )
    return match


def frame(name):
    img = cv2.imread(str(SCREENSHOTS / "friend_point_summon" / f"jp_{name}.png"))
    assert img is not None
    return img


@pytest.mark.parametrize("height", [720, 1080, 1440])
@pytest.mark.parametrize("name,expected", [
    ("home", ["hundred", "cost"]),
    ("confirm", ["popup", "close", "currency", "count", "price", "settings", "decide"]),
    ("ten", ["popup", "close", "currency", "settings", "decide"]),
    ("result", ["again", "formation", "result"]),
])
def test_jp_friend_controls(probe, height, name, expected):
    img = cv2.resize(frame(name), (height * 16 // 9, height), interpolation=cv2.INTER_AREA)
    img = cv2.imdecode(cv2.imencode(".jpg", img, [cv2.IMWRITE_JPEG_QUALITY, 80])[1], 1)
    for key in ["hundred", "cost", "popup", "close", "currency", "count", "price", "settings",
                "decide", "again", "formation", "result"]:
        hit = probe(img, key)
        assert hit.get("found") == (key in expected), (name, key, hit)
        if hit["found"] and key in {"hundred", "decide", "again"}:
            x, y = {"hundred": (.688, .718), "decide": (.654, .78), "again": (.598, .934)}[key]
            assert hit["x"] == pytest.approx(x, abs=.018)
            assert hit["y"] == pytest.approx(y, abs=.018)


@pytest.mark.parametrize("key,region", [
    ("currency", (290, 265, 722, 331)), ("price", (735, 261, 985, 334)),
    ("count", (1160, 268, 1385, 334)), ("settings", (793, 651, 1136, 746)),
    ("decide", (1074, 797, 1454, 899)),
])
def test_incomplete_jp_dialog(probe, key, region):
    img = frame("confirm")
    x, y, right, bottom = region
    img[y:bottom, x:right] = 0
    assert not probe(img, key)["found"]
