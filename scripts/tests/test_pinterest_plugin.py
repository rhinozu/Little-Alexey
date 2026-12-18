"""Tests for Little Alexey's Pinterest yt-dlp plugin (no network).

Run with the yt-dlp source of the pinned release on the path:
    PYTHONPATH=<yt-dlp-2026.12.12> python3 -I scripts/tests/test_pinterest_plugin.py
The pin API answer (HTTP 403) and the embed data are simulated in the shapes Pinterest uses.
"""
import os
import sys
import unittest
from unittest import mock

for entry in os.environ.get('PYTHONPATH', '').split(os.pathsep):
    if entry and entry not in sys.path:
        sys.path.insert(0, entry)

import yt_dlp.globals
from yt_dlp import YoutubeDL
from yt_dlp.networking.exceptions import HTTPError
from yt_dlp.plugins import load_all_plugins
from yt_dlp.utils import ExtractorError

HERE = os.path.dirname(os.path.abspath(__file__))
yt_dlp.globals.plugin_dirs.value = [os.path.join(HERE, '..', '..', 'src-tauri', 'ytdlp-plugins')]
load_all_plugins()
from yt_dlp_plugins.extractor.little_alexey_pinterest import NO_VIDEO, LittleAlexeyPinterestIE, ladder_size, served_size, video_lists  # noqa: E402

PIN = '373939575332263872'


def mp4(name, height=720):
    return {'url': f'https://v1.pinimg.com/videos/mc/720p/{name}.mp4', 'width': height * 9 // 16, 'height': height, 'duration': 12000}


def pin(**extra):
    data = {'id': PIN, 'title': 'Пин', 'domain': 'Uploaded by user', 'embed': None, 'videos': None,
            'story_pin_data': None, 'images': {'564x': {'url': 'https://i.pinimg.com/564x/a.jpg', 'width': 564, 'height': 1000}}}
    data.update(extra)
    return data


class Fake403(Exception):
    pass


def run(data, url=f'https://ru.pinterest.com/pin/{PIN}/'):
    ydl = YoutubeDL({'quiet': True, 'skip_download': True})
    ie = ydl.get_info_extractor(LittleAlexeyPinterestIE.ie_key())
    forbidden = ExtractorError('HTTP Error 403', cause=HTTPError(mock.Mock(status=403, reason='Forbidden', headers={}, url=url, read=lambda: b'')))

    def download_json(self, url_or_request, *args, **kwargs):
        if 'widgets.pinterest.com' in str(url_or_request):
            return {'status': 'success', 'data': [data]}
        raise forbidden

    with mock.patch.object(LittleAlexeyPinterestIE, '_download_json', download_json), \
            mock.patch.object(LittleAlexeyPinterestIE, '_extract_m3u8_formats', lambda self, url, *a, **k: [{'url': url, 'format_id': 'hls-720', 'ext': 'mp4', 'protocol': 'm3u8_native'}]):
        return ie.extract(url)


def served(width, height, name='f48901bd'):
    """An entry of the embed data: Pinterest gives the original's size next to the 720w file."""
    return {'url': f'https://v1.pinimg.com/videos/iht/expMp4/f4/89/01/{name}_720w.mp4', 'width': width, 'height': height, 'duration': 5433.0}


class ServedSizeTest(unittest.TestCase):
    """The size reported for V_720P is that of the served 720w file, not of the original upload."""

    def size(self, width, height):
        entry = served(width, height)
        return served_size(entry['url'], entry)

    def test_vertical_video(self):
        # Real pin 1030339221004936359: embed 1080x1350, FFprobe of the downloaded file 720x900.
        self.assertEqual(self.size(1080, 1350), (720, 900))
        self.assertEqual(self.size(1080, 1920), (720, 1280))

    def test_horizontal_video(self):
        # A wide original with a 1054-pixel short side: the 720w file is 414 pixels high.
        self.assertEqual(self.size(1833, 1054), (720, 414))
        self.assertEqual(self.size(1920, 1080), (720, 405))

    def test_square_video(self):
        # Real pin 858709853996910506: embed 2160x2160, file …_720w.mp4.
        self.assertEqual(self.size(2160, 2160), (720, 720))

    def test_original_smaller_than_variant_keeps_its_size(self):
        self.assertEqual(self.size(480, 854), (480, 854))

    def test_unknown_original_size_gives_the_width_only(self):
        self.assertEqual(self.size(None, None), (720, None))

    def test_other_urls_keep_the_reported_size(self):
        self.assertEqual(served_size('https://v1.pinimg.com/videos/mc/720p/a.mp4', {'width': 405, 'height': 720}), (405, 720))

    def test_hls_ladder_gives_the_real_mp4_size(self):
        # Real pin 373939575332263872 (Windows live test 17.12.2026): HLS steps up to 702x396, the
        # V_720P file measured by FFprobe is 702x396, the estimate from its name was 720x406.
        hls = [{'format_id': f'V_HLSV4-{w}', 'protocol': 'm3u8_native', 'width': w, 'height': h, 'vcodec': 'avc1.640815'}
               for w, h in ((234, 132), (390, 220), (546, 308), (702, 396))]
        audio = {'format_id': 'V_HLSV4-audio1-1', 'protocol': 'm3u8_native', 'vcodec': 'none'}
        mp4_ = {'format_id': 'V_720P', 'url': 'https://v1.pinimg.com/a_720w.mp4', 'width': 720, 'height': 406}
        ladder_size(hls + [audio, mp4_])
        self.assertEqual((mp4_['width'], mp4_['height']), (702, 396))

    def test_without_hls_sizes_the_estimate_stays(self):
        mp4_ = {'format_id': 'V_720P', 'url': 'https://v1.pinimg.com/a_720w.mp4', 'width': 720, 'height': 900}
        ladder_size([mp4_, {'format_id': 'hls-720', 'protocol': 'm3u8_native'}])
        self.assertEqual((mp4_['width'], mp4_['height']), (720, 900))

    def test_extracted_format_carries_the_served_size(self):
        info = run(pin(is_video=True, videos={'video_list': {'V_720P': served(1833, 1054)}}))
        (format_,) = info['formats']
        self.assertEqual((format_['width'], format_['height']), (720, 414))


class PinterestPluginTest(unittest.TestCase):
    def test_ordinary_video_pin(self):
        info = run(pin(is_video=True, videos={'video_list': {'V_720P': mp4('a'), 'V_HLSV4': {'url': 'https://v1.pinimg.com/videos/hls/a.m3u8'}}}))
        self.assertNotEqual(info.get('_type'), 'playlist')
        self.assertEqual(info['id'], PIN)
        self.assertEqual(len(info['formats']), 2)
        self.assertEqual(info['duration'], 12.0)

    def test_carousel_with_two_videos_and_an_image_gives_two_separate_videos(self):
        carousel = {'carousel_slots': [
            {'id': '1', 'videos': {'video_list': {'V_720P': mp4('one')}}},
            {'id': '2', 'images': {'564x': {'url': 'https://i.pinimg.com/564x/b.jpg'}}},
            {'id': '3', 'videos': {'video_list': {'V_720P': mp4('three')}}},
        ]}
        info = run(pin(carousel_data=carousel))
        self.assertEqual(info['_type'], 'playlist')
        entries = list(info['entries'])
        self.assertEqual([entry['id'] for entry in entries], [f'{PIN}-1', f'{PIN}-2'])
        self.assertEqual(entries[0]['title'], 'Пин — видео 1 из 2')
        self.assertTrue(all(entry['formats'][0]['url'].endswith('.mp4') for entry in entries), 'no images instead of videos')

    def test_story_pin_pages_become_separate_videos_and_duplicates_are_dropped(self):
        story = {'pages': [
            {'blocks': [{'block_type': 3, 'video': {'video_list': {'V_EXP7': mp4('p1')}}}]},
            {'blocks': [{'block_type': 2, 'image': {'images': {'originals': {'url': 'https://i.pinimg.com/o.jpg'}}}}]},
            {'blocks': [{'block_type': 3, 'video': {'video_list': {'V_EXP7': mp4('p3')}}}]},
            {'blocks': [{'block_type': 3, 'video': {'video_list': {'V_EXP7': mp4('p3')}}}]},
        ]}
        info = run(pin(story_pin_data=story))
        self.assertEqual(len(list(info['entries'])), 2)

    def test_single_story_page_is_one_video(self):
        info = run(pin(story_pin_data={'pages': [{'blocks': [{'video': {'video_list': {'V_EXP7': mp4('only')}}}]}]}))
        self.assertNotEqual(info.get('_type'), 'playlist')
        self.assertEqual(info['id'], PIN)

    def test_image_pin_or_hidden_carousel_reports_no_video_and_no_image(self):
        with self.assertRaises(ExtractorError) as caught:
            run(pin(is_video=False))
        self.assertIn('нет видео', str(caught.exception))
        self.assertIn('после входа', NO_VIDEO)

    def test_regional_domains_are_handled_by_the_plugin(self):
        for url in [f'https://ru.pinterest.com/pin/{PIN}/', f'https://www.pinterest.de/pin/{PIN}/', f'https://pinterest.co.uk/pin/{PIN}/',
                    f'https://www.pinterest.ru/pin/{PIN}/', f'https://ru.pinterest.com/pin/some-title--{PIN}/']:
            self.assertTrue(LittleAlexeyPinterestIE.suitable(url), url)

    def test_video_lists_ignore_videos_outside_the_pin_content(self):
        data = pin(pinner={'video_list': {'V': mp4('profile')}}, videos={'video_list': {'V_720P': mp4('a')}})
        self.assertEqual(len(video_lists(data)), 1)


if __name__ == '__main__':
    unittest.main(verbosity=2)
