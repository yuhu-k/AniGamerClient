"""CLI entry point for the Bahamut Ani-Gamer desktop client."""

from __future__ import annotations

import argparse
import sys

from . import DEFAULT_SN, DEFAULT_URL, __version__
from .app import run_app


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        prog="ani-gamer-client",
        description="巴哈姆特動畫瘋（ani.gamer.com.tw）GTK4 + WebKit6 桌面播放器",
    )
    parser.add_argument(
        "target",
        nargs="?",
        default=DEFAULT_URL,
        help=f"影片 sn 編號或完整網址（預設：{DEFAULT_SN}）",
    )
    parser.add_argument(
        "--version",
        action="version",
        version=f"%(prog)s {__version__}",
    )
    args = parser.parse_args(argv)
    return run_app(args.target)


if __name__ == "__main__":
    sys.exit(main())
