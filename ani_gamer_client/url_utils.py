"""URL/SN normalization and Cookie parsing utilities."""

from __future__ import annotations

import json
import re
from dataclasses import dataclass
from typing import List, Optional
from urllib.parse import parse_qs, urlparse

from . import DEFAULT_URL

ALLOWED_DOMAINS = (
    "ani.gamer.com.tw",
    "user.gamer.com.tw",
    "www.gamer.com.tw",
    "gamer.com.tw",
)


@dataclass(frozen=True)
class ParsedCookie:
    name: str
    value: str
    domain: str = ".gamer.com.tw"
    path: str = "/"
    secure: bool = True
    http_only: bool = False


def extract_sn(text: str) -> Optional[str]:
    """Extract numeric `sn` from a raw number, `sn=12345`, or full URL."""
    raw = text.strip()
    if not raw:
        return None
    if re.fullmatch(r"\d+", raw):
        return raw
    match = re.search(r"(?:[?&]|^)sn=(\d+)", raw)
    if match:
        return match.group(1)
    return None


def normalize_target_url(user_input: str) -> str:
    """Normalize user input (SN or URL) into a valid ani.gamer.com.tw URL."""
    raw = (user_input or "").strip()
    if not raw:
        return DEFAULT_URL

    # Plain SN or "sn=53391"
    if re.fullmatch(r"(?:sn=)?\d+", raw):
        sn = extract_sn(raw)
        return f"https://ani.gamer.com.tw/animeVideo.php?sn={sn}"

    # Prepend https:// if user omitted scheme
    if not raw.startswith(("http://", "https://")):
        raw = "https://" + raw

    parsed = urlparse(raw)
    host = (parsed.hostname or "").lower()

    # If it's animeVideo.php with an sn, normalize cleanly to https
    if host == "ani.gamer.com.tw" and parsed.path.endswith("animeVideo.php"):
        qs = parse_qs(parsed.query)
        if "sn" in qs and qs["sn"] and qs["sn"][0].isdigit():
            return f"https://ani.gamer.com.tw/animeVideo.php?sn={qs['sn'][0]}"

    if any(host == d or host.endswith("." + d) for d in ALLOWED_DOMAINS):
        return parsed._replace(scheme="https").geturl()

    raise ValueError(
        f"不支援的網址網域：{host or raw}（僅支援 gamer.com.tw / ani.gamer.com.tw 或純數字 sn）"
    )


def parse_cookie_input(raw_text: str) -> List[ParsedCookie]:
    """Parse browser cookies from either a Cookie header string or JSON export."""
    text = (raw_text or "").strip()
    if not text:
        return []

    # 1. Try JSON array (e.g., Cookie-Editor / EditThisCookie export)
    if text.startswith("[") or text.startswith("{"):
        try:
            data = json.loads(text)
            if isinstance(data, dict):
                # Support {name: value} mapping or single cookie object
                if "name" in data and "value" in data:
                    data = [data]
                else:
                    return [
                        ParsedCookie(name=str(k).strip(), value=str(v).strip())
                        for k, v in data.items()
                        if str(k).strip()
                    ]
            if isinstance(data, list):
                cookies: List[ParsedCookie] = []
                for item in data:
                    if not isinstance(item, dict):
                        continue
                    name = str(item.get("name", "")).strip()
                    value = str(item.get("value", "")).strip()
                    if not name:
                        continue
                    domain = str(item.get("domain") or ".gamer.com.tw").strip()
                    path = str(item.get("path") or "/").strip()
                    secure = bool(item.get("secure", True))
                    http_only = bool(item.get("httpOnly", False))
                    cookies.append(
                        ParsedCookie(
                            name=name,
                            value=value,
                            domain=domain,
                            path=path,
                            secure=secure,
                            http_only=http_only,
                        )
                    )
                return cookies
        except json.JSONDecodeError:
            pass

    # 2. Fallback: raw "Cookie: k1=v1; k2=v2" header string
    cleaned = re.sub(r"^cookie\s*:\s*", "", text, flags=re.IGNORECASE)
    result: List[ParsedCookie] = []
    for part in cleaned.split(";"):
        part = part.strip()
        if not part or "=" not in part:
            continue
        name, value = part.split("=", 1)
        name = name.strip()
        value = value.strip()
        if name:
            result.append(ParsedCookie(name=name, value=value))
    return result
