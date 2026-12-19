"""JP battle-load recovery is deliberately limited to positively identified UI."""

# Fixtures preserve the real control regions at their original coordinates.
# Unrelated account, inventory and artwork regions are blank.
import cv2
import pytest

from mash_cv.detection.elements import _find_element_by_name
from mash_cv.detection.screen import _detect_screen
from ..paths import SCREENSHOTS, SERVERS


@pytest.fixture
def jp(cv_session):
    for name in ("shared", "jp"):
        root = SERVERS / name
        cv_session.store.load_templates(
            str(root / "templates"), append=name == "jp",
            key_prefix="shared" if name == "shared" else "",
        )
        cv_session.settings.load_config(str(root / "cv.json"), merge=name == "jp")
    return cv_session


def capture(name):
    image = cv2.imread(str(SCREENSHOTS / "reconnect" / f"jp_{name}.png"))
    assert image is not None
    return image


@pytest.mark.parametrize("size", [(1920, 1080), (1280, 720), (2560, 1440)])
@pytest.mark.parametrize("name, expected", [
    ("download_retry", "DownloadRetry"),
    ("game_server_retry", "DownloadRetry"),
    ("battle_loading", "BattleLoading"),
])
def test_jp_load_recovery(jp, size, name, expected):
    image = cv2.resize(capture(name), size, interpolation=cv2.INTER_AREA)
    result = _detect_screen(jp.settings, jp.store, image)
    assert result["screen"] == expected
    button = _find_element_by_name(
        jp.ocr_service, jp.settings, jp.store, image, "DownloadRetry", "retry"
    )
    if expected == "DownloadRetry":
        assert button["found"]
        assert button["x"] == pytest.approx(0.655, abs=0.01)
        assert button["y"] == pytest.approx(0.782, abs=0.01)
    else:
        assert not button["found"]


@pytest.mark.parametrize("name, y1, y2, x1, x2, forbidden", [
    ("download_retry", 350, 430, 385, 1530, "DownloadRetry"),
    ("download_retry", 790, 910, 1040, 1460, "DownloadRetry"),
    ("battle_loading", 240, 350, 820, 1090, "BattleLoading"),
    ("battle_loading", 990, 1070, 1370, 1640, "BattleLoading"),
])
def test_jp_recovery_rejects_partial_matches(jp, name, y1, y2, x1, x2, forbidden):
    image = capture(name)
    image[y1:y2, x1:x2] = 0
    assert _detect_screen(jp.settings, jp.store, image)["screen"] != forbidden
