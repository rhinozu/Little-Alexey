# Little Alexey: Pinterest fallback for yt-dlp (public domain / Unlicense, like yt-dlp itself).
#
# Since 16.12.2026 Pinterest answers its own pin API (/resource/PinResource/get/) with HTTP 403 and
# sends anonymous visitors of a pin page to the sign-in page. The public embed service that other
# sites use to show pins (widgets.pinterest.com) still returns the pin with its video list, and the
# video files on v1.pinimg.com are served to anyone. This plugin tries the normal extractor first
# and only then reads the embed data. No sign-in, cookies or protections are involved.

import re
import urllib.parse

from yt_dlp.extractor.common import InfoExtractor
from yt_dlp.extractor.pinterest import PinterestIE
from yt_dlp.networking.exceptions import HTTPError
from yt_dlp.utils import ExtractorError, determine_ext, float_or_none, int_or_none, traverse_obj, unescapeHTML, url_or_none

_EMBED_API = 'https://widgets.pinterest.com/v3/pidgets/pins/info/'
_TEXT_FIELDS = ('title', 'grid_title', 'description', 'seo_description')
# Where Pinterest keeps videos of a pin: an ordinary video pin, the pages of a Story/Idea pin and the
# slots of a carousel. Every `video_list` found there is one video; images are never taken.
_VIDEO_ROOTS = ('videos', 'story_pin_data', 'carousel_data')
NO_VIDEO = ('В этом пине нет видео в открытых данных Pinterest: это изображение или карусель/идея, '
            'видео которой Pinterest показывает только после входа в аккаунт')


def video_lists(data):
    """All distinct video lists of a pin, in the order Pinterest shows them."""
    found, seen = [], set()

    def walk(node):
        if isinstance(node, dict):
            candidate = node.get('video_list')
            if isinstance(candidate, dict):
                urls = tuple(sorted(
                    entry['url'] for entry in candidate.values()
                    if isinstance(entry, dict) and url_or_none(entry.get('url'))))
                if urls and urls not in seen:
                    seen.add(urls)
                    found.append(candidate)
            for key, value in node.items():
                if key != 'video_list':
                    walk(value)
        elif isinstance(node, list):
            for value in node:
                walk(value)

    for key in _VIDEO_ROOTS:
        walk(data.get(key))
    return found


def served_size(url, entry):
    """Frame size of the MP4 that is actually served.

    In the embed data every entry of a video list carries the size of the original upload: the entry
    V_720P of a 2160x2160 video says 2160x2160, while its file (…_720w.mp4) is 720 pixels wide. The
    file name holds the real width, and the height follows from the original's proportions."""
    width, height = int_or_none(entry.get('width')), int_or_none(entry.get('height'))
    match = re.search(r'_(\d+)w\.mp4(?:$|[?#])', url)
    if not match:
        return width, height
    served = int(match.group(1))
    if not width or not height:
        return served, None
    if width <= served:
        return width, height  # the original is not wider than the variant: Pinterest does not upscale
    return served, round(height * served / width)


def ladder_size(formats):
    """The served MP4 has the frame of the HLS ladder's top step, when the ladder is known.

    The …_720w.mp4 file is encoded on the same size grid as the HLS variants, so it is not always
    720 pixels wide: pin 373939575332263872 has HLS steps 234x132 … 702x396 and its V_720P file is
    702x396 (FFprobe), not the 720x406 that the file name and the original's proportions give. When
    HLS variants with sizes exist, an MP4 takes the size of the largest one that is not wider than
    the MP4's own estimate; without them the estimate from served_size() stays."""
    steps = [f for f in formats if f.get('protocol') == 'm3u8_native' and f.get('width') and f.get('height')
             and f.get('vcodec') != 'none']
    if not steps:
        return formats
    for f in formats:
        if f.get('protocol') == 'm3u8_native' or not f.get('width'):
            continue
        fitting = [s for s in steps if s['width'] <= f['width']]
        if fitting:
            top = max(fitting, key=lambda s: s['width'] * s['height'])
            f['width'], f['height'] = top['width'], top['height']
    return formats


class LittleAlexeyPinterestIE(PinterestIE, plugin_name='little_alexey'):
    def _real_extract(self, url):
        video_id = self._match_id(url)
        try:
            return super()._real_extract(url)
        except ExtractorError as error:
            status = getattr(error.cause, 'status', None)
            if not isinstance(error.cause, HTTPError) or status not in (401, 403, 404):
                raise
            self.write_debug(f'Pinterest pin API answered HTTP {status}; using the public embed data')
        return self._from_embed(video_id)

    def _from_embed(self, video_id):
        response = self._download_json(
            _EMBED_API, video_id, 'Download embed JSON metadata', query={'pin_ids': video_id})
        data = traverse_obj(response, ('data', lambda _, pin: str(pin.get('id')) == video_id), get_all=False)
        if not isinstance(data, dict):
            raise ExtractorError(
                'Pinterest не отдаёт этот пин без входа в аккаунт (пин скрыт или удалён)', expected=True)
        for key in _TEXT_FIELDS:
            if isinstance(data.get(key), str):
                data[key] = unescapeHTML(data[key]).strip() or None
        if not data.get('title'):
            data['title'] = traverse_obj(data, ('board', 'name'))
        return self._extract_video(data)

    def _extract_video(self, data, extract_formats=True):
        """Every video of the pin: one video gives one result, several give a list of separate videos."""
        domain = (data.get('domain') or '').lower()
        if domain != 'uploaded by user' and traverse_obj(data, ('embed', 'src')):
            return super()._extract_video(data, extract_formats)
        pin_id = str(data['id'])
        base = super()._extract_video(data, extract_formats=False)
        base.pop('formats', None)
        title = base.get('title') or f'Pinterest {pin_id}'
        lists = video_lists(data)
        if not lists:
            raise ExtractorError(NO_VIDEO, expected=True)
        entries = []
        for number, video_list in enumerate(lists, 1):
            formats, duration = self._formats(video_list, pin_id)
            if not formats:
                continue
            entries.append({
                **base,
                'id': pin_id if len(lists) == 1 else f'{pin_id}-{number}',
                'title': title if len(lists) == 1 else f'{title} — видео {number} из {len(lists)}',
                'formats': formats,
                'duration': duration,
            })
        if not entries:
            raise ExtractorError(NO_VIDEO, expected=True)
        if len(entries) == 1:
            return entries[0]
        return self.playlist_result(entries, pin_id, title, base.get('description'))

    def _formats(self, video_list, pin_id):
        formats, duration = [], None
        for format_id, entry in video_list.items():
            if not isinstance(entry, dict):
                continue
            format_url = url_or_none(entry.get('url'))
            if not format_url:
                continue
            duration = duration or float_or_none(entry.get('duration'), scale=1000)
            if 'hls' in format_id.lower() or determine_ext(format_url) == 'm3u8':
                formats.extend(self._extract_m3u8_formats(
                    format_url, pin_id, 'mp4', entry_protocol='m3u8_native', m3u8_id=format_id, fatal=False))
            else:
                width, height = served_size(format_url, entry)
                formats.append({
                    'url': format_url,
                    'format_id': format_id,
                    'width': width,
                    'height': height,
                    'duration': duration,
                })
        return ladder_size(formats), duration


class LittleAlexeyPinItIE(InfoExtractor, plugin_name='little_alexey'):
    """pin.it short links: the redirect chain ends on the sign-in page for anonymous visitors,
    but it carries the pin id, which is all the Pinterest extractor needs."""
    IE_NAME = 'pinterest:short'
    _VALID_URL = r'https?://pin\.it/(?P<id>[\w-]+)'

    def _real_extract(self, url):
        short_id = self._match_id(url)
        handle = self._request_webpage(url, short_id, 'Resolve short link', fatal=True)
        final = urllib.parse.unquote(handle.url)
        pin_id = self._search_regex(r'/pin/(?:[\w-]+--)?(\d+)', final, 'pin id')
        return self.url_result(f'https://www.pinterest.com/pin/{pin_id}/', PinterestIE, pin_id)
