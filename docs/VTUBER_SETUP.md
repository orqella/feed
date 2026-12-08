# VTuber starter setup

This is the local starter configuration installed for this Feed database. It
is intentionally hidden by default: enable **Show hidden sources, folders, channels,
and their items** in the hidden-items section to reveal the `VTuber` channel, its
sources, and the VTuber folder tree.

## Folder tree

```text
VTuber
├─ Agencies
│  ├─ JP
│  └─ Global
├─ Talents
│  ├─ JP
│  └─ Global
├─ Indie
├─ Music
├─ Clips
├─ News
└─ Community
```

Folders whose sources are all hidden disappear along with them. When the
hidden-source toggle is off, the VTuber tree is not shown; when it is on, the
tree and its sources return.

## Source labels

Every source has `vtuber`. Creator sources add `vtuber-creator` and one region
label (`vtuber-jp` or `vtuber-global`). Indie sources add `vtuber-indie`.
Clips, news, and community sources use `vtuber-clips`, `vtuber-news`, and
`vtuber-community` and do not get `vtuber-creator`, so they stay out of the
creator content views.

| Folder | Sources |
| --- | --- |
| Agencies / JP | hololive, Hololive ID, HOLOSTARS, Nijisanji, VEE |
| Agencies / Global | hololive English, VShojo, Phase Connect |
| Talents / JP | Hoshimachi Suisei, Tokoyami Towa |
| Talents / Global | Ayunda Risu, Moona Hoshinova, Kobo Kanaeru, Mori Calliope, Takanashi Kiara, Ninomae Ina'nis, Gawr Gura, Watson Amelia, Vox Akuma, Luca Kaneshiro, Millie Parfait, Enna Alouette, Pipkin Pippa, Ironmouse, Projekt Melody |
| Indie | Bao, Haruka Karibu, Shylily, Dokibird, PorcelainMaid, K9KURO |
| Music | RIOT MUSIC |
| Clips | Hololive Clips, Nijisanji Clips |
| News | VTuber News Drop, PANORA, Mogura VR, Anime News Network |
| Community | `vt.social` hashtags `VTuber`, `VTuberEN`, `VTuberJP`, `VTuberArt` |

There are 42 sources in this starter set. The news sources use RSS; community sources use the Mastodon hashtag adapter.
The YouTube sources resolve their handles on first refresh and are spaced
across the same host by the scheduler.

## One channel, several views

The hidden **VTuber** channel uses the base source label `vtuber`, sort
**Newest**, and these toggles:

| View | Required source labels | Rules |
| --- | --- | --- |
| Debuts | `vtuber-creator` | Include debut, new gen/wave, 3D, new outfit, anniversary, birthday, milestone, graduation, concert, audition |
| Streams | `vtuber-creator` | Include live, stream, collab, karaoke, zatsudan, gaming, watchalong; exclude clip, highlights, news |
| Music | `vtuber-creator` | Include MV, music video, cover, original song, single, album, karaoke, concert, 歌ってみた, オリジナル曲, カバー; exclude clip, highlights |
| Clips | `vtuber-clips` | — |
| News | `vtuber-news` | Include vtuber, v-tuber, バーチャル |
| Indie | `vtuber-indie` | — |
| Community | `vtuber-community` | — |
| JP | `vtuber-jp` | — |
| Global | `vtuber-global` | — |

Selecting **All** clears the active view. Views are configured in the channel
editor and combine with the channel's base filter and source membership; they
do not change them.


## Twitch

The starter roster is YouTube/RSS/Mastodon because Twitch requires a local
Twitch application connection. To add Twitch channels, create a Twitch app in
the developer console, add its Client ID/Secret under **Sources → Connections**,
then add **Twitch channel** sources with `content = Live and VODs`. Suggested
folder: `VTuber/Twitch`; labels `vtuber`, `vtuber-creator`, and the appropriate
region label. Use the same channel views; no extra channel is needed.
