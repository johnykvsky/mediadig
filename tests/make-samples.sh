#!/bin/sh
# Makes small test files with ffmpeg. Usage: make-samples.sh FOLDER
set -eu
out=${1:?folder missing}
mkdir -p "$out"
cd "$out"

ff() { ffmpeg -nostdin -hide_banner -loglevel error -y "$@"; }
V="-f lavfi -i testsrc2=size=640x360:rate=25:duration=4"
V2="-f lavfi -i testsrc2=size=1280x720:rate=30000/1001:duration=4"
A="-f lavfi -i sine=frequency=440:sample_rate=48000:duration=4"
S="-ac 2"

cat > sub.srt <<'X'
1
00:00:00,500 --> 00:00:01,500
Hello there

2
00:00:02,000 --> 00:00:03,250
Second line
and a third
X
cat > meta.txt <<'X'
;FFMETADATA1
title=Sample film
artist=Some Artist
album=Some Album
genre=Test
date=2024
comment=A comment
[CHAPTER]
TIMEBASE=1/1000
START=0
END=2000
title=Opening
[CHAPTER]
TIMEBASE=1/1000
START=2000
END=4000
title=Ending
X
ff -f lavfi -i testsrc2=size=320x240:rate=1:duration=1 -frames:v 1 -update 1 img.jpg
ff -f lavfi -i testsrc2=size=320x240:rate=1:duration=1 -frames:v 1 -update 1 img.png
ff -f lavfi -i testsrc2=size=320x240:rate=5:duration=1 img.gif
ff -f lavfi -i testsrc2=size=320x240:rate=1:duration=1 -frames:v 1 -c:v libwebp img.webp
ff -f lavfi -i testsrc2=size=320x240:rate=1:duration=1 -frames:v 1 -c:v libwebp -lossless 1 img-lossless.webp
ff -f lavfi -i testsrc2=size=320x240:rate=5:duration=1 -c:v libwebp_anim img-anim.webp
ff -i sub.srt sub.ass

ff $V $A -i meta.txt -map 0 -map 1 -map_metadata 2 -map_chapters 2 $S -c:v libx264 -pix_fmt yuv420p -c:a aac -b:a 128k -movflags +faststart avc-aac.mp4
ff $V2 $A -map 0 -map 1 $S -c:v libx265 -pix_fmt yuv420p10le -tag:v hvc1 -x265-params "log-level=error:colorprim=bt2020:transfer=smpte2084:colormatrix=bt2020nc:master-display=G(13250,34500)B(7500,3000)R(34000,16000)WP(15635,16450)L(10000000,1):max-cll=1000,400:hdr10=1" -c:a ac3 -b:a 192k hevc-hdr10-ac3.mp4
ff $V $A $S -c:v libx264 -pix_fmt yuv420p -c:a aac -movflags frag_keyframe+empty_moov+default_base_moof frag.mp4
ff $V $A $S -c:v libx264 -pix_fmt yuv420p -c:a pcm_s16le avc-pcm.mov
ff $V $A -i sub.srt -map 0 -map 1 -map 2 $S -c:v libx264 -pix_fmt yuv420p -c:a eac3 -c:s mov_text -metadata:s:a:0 language=eng -metadata:s:s:0 language=pol avc-eac3-sub.mp4
ff $V $A -i sub.srt -i meta.txt -map 0 -map 1 -map 2 -map 2 -map_metadata 3 -map_chapters 3 $S -c:v libx264 -pix_fmt yuv420p -c:a flac -c:s:0 srt -c:s:1 ass -metadata:s:a:0 language=pol -metadata:s:a:0 title="Main audio" -metadata:s:s:0 language=eng avc-flac-subs.mkv
ff $V $A $S -strict -2 -c:v libx265 -x265-params log-level=error -pix_fmt yuv420p -c:a dca -b:a 768k hevc-dts.mkv
ff $V $A $S -c:v mpeg2video -b:v 2M -c:a pcm_s24le mpeg2-pcm.mkv
ff $V $A $S -c:v libsvtav1 -svtav1-params "" -c:a libopus av1-opus.mkv 2>/dev/null || ff $V $A $S -c:v libsvtav1 -c:a libopus av1-opus.mkv
ff $V $A $S -c:v libsvtav1 -c:a libopus av1-opus.mp4
ff $V $A $S -c:v libvpx-vp9 -deadline realtime -c:a libopus vp9-opus.webm
ff $V $A $S -c:v libvpx -deadline realtime -c:a libvorbis vp8-vorbis.webm
ff $V $A $S -c:v mpeg4 -vtag XVID -b:v 1M -c:a libmp3lame -b:a 128k mpeg4-mp3.avi
ff $V $A $S -c:v libx264 -pix_fmt yuv420p -c:a ac3 avc-ac3.avi
ff $V $A -map 0 -map 1 -map 1 $S -c:v libx264 -pix_fmt yuv420p -c:a:0 aac -c:a:1 ac3 -metadata:s:a:0 language=eng -metadata:s:a:1 language=pol -metadata service_name=Chan -metadata service_provider=Prov avc-aac-ac3.ts
ff $V $A $S -c:v libx265 -x265-params log-level=error -pix_fmt yuv420p -c:a eac3 -mpegts_m2ts_mode 1 hevc-eac3.m2ts
ff $V $A $S -c:v mpeg2video -b:v 2M -c:a mp2 mpeg2-mp2.ts

T="-map_metadata 1"
ff $A -i meta.txt $T $S -c:a libmp3lame -b:a 192k cbr.mp3
ff $A -i meta.txt $T $S -c:a libmp3lame -q:a 2 vbr.mp3
ff $A -i img.jpg -i meta.txt -map 0 -map 1 -map_metadata 2 $S -c:a libmp3lame -b:a 128k -c:v copy -disposition:v attached_pic cover.mp3
ff $A -i img.jpg -i meta.txt -map 0 -map 1 -map_metadata 2 $S -c:a flac -c:v copy -disposition:v attached_pic cover.flac
ff $A -i img.jpg -i meta.txt -map 0 -map 1 -map_metadata 2 $S -c:a aac -c:v copy -disposition:v attached_pic cover.m4a
ff $A -i meta.txt $T $S -c:a libvorbis tags.ogg
ff $A -i meta.txt $T $S -c:a libopus tags.opus
ff $A -i meta.txt $T $S -c:a pcm_s16le pcm16.wav
ff $A $S -c:a pcm_s24le -ar 96000 pcm24.wav
ff -f lavfi -i "anoisesrc=d=2:r=48000,pan=5.1|c0=c0|c1=c0|c2=c0|c3=c0|c4=c0|c5=c0" -c:a ac3 surround.ac3
ff -f lavfi -i "anoisesrc=d=2:r=48000,pan=5.1|c0=c0|c1=c0|c2=c0|c3=c0|c4=c0|c5=c0" -c:a eac3 surround.eac3
ff -f lavfi -i "anoisesrc=d=2:r=48000,pan=5.1(side)|c0=c0|c1=c0|c2=c0|c3=c0|c4=c0|c5=c0" -strict -2 -c:a dca -b:a 1509k surround.dts
ff $A $S -c:a aac raw.aac
ff $V -c:v libx264 -pix_fmt yuv420p raw.h264
ff $V -c:v libx265 -x265-params log-level=error raw.hevc

# Discs, Windows Media, Flash Video, lossless audio
VD="-f lavfi -i testsrc2=size=720x576:rate=25:duration=4"
N="-f lavfi -i anoisesrc=d=2:r=48000,pan=5.1|c0=c0|c1=c0|c2=c0|c3=c0|c4=c0|c5=c0"
G="-metadata title=Song -metadata artist=Band -metadata comment=Nice"
ff $VD $A $S -target pal-dvd dvd.vob &
ff $V $A $S -c:v mpeg1video -c:a mp2 -f mpeg mpeg1.mpg &
ff $V $A $S $G -c:v wmv2 -b:v 1M -c:a wmav2 -b:a 128k wmv2.wmv &
ff $A $S $G -c:a wmav2 -b:a 128k sound.wma &
ff $V $A $S -c:v libx264 -pix_fmt yuv420p -c:a aac avc-aac.flv &
ff $V $A $S -ar 44100 -c:v flv1 -b:v 1M -c:a libmp3lame flv1-mp3.flv &
ff $N -strict -2 -c:a truehd surround.thd &
ff $N -strict -2 -c:a truehd -f matroska truehd.mka &
ff $A $S $G -c:a wavpack sound.wv &
if command -v heif-enc >/dev/null; then heif-enc img.png -o img.heic >/dev/null & fi
if command -v avifenc >/dev/null; then avifenc img.png img.avif >/dev/null & fi
wait

# Less usual pictures
ff $V $A $S -vf interlace -c:v libx264 -pix_fmt yuv420p -flags +ilme+ildct -x264opts tff=1 -c:a aac interlaced-avc.mp4 &
ff $V $A $S -vf interlace -c:v mpeg2video -flags +ilme+ildct -b:v 3M -bf 2 -c:a ac3 interlaced-mpeg2.ts &
ff $V $S -vf setsar=4/3 -r 24000/1001 -c:v libx264 -pix_fmt yuv420p -profile:v main -bf 0 anamorphic-23976.mkv &
ff $V $S -vf "select='not(eq(mod(n,5),3))'" -fps_mode vfr -c:v libx264 -pix_fmt yuv422p10le vfr-422.mp4 &
ff $V -c:v libx265 -x265-params log-level=error -pix_fmt yuv444p12le hevc-444-12.mkv &
ff $A -ac 1 -ar 44100 -c:a aac mono-44100.m4a &
ff $A $S -ar 44100 -c:a libmp3lame -write_xing 0 -id3v2_version 0 -write_id3v1 1 -metadata title=Old plain.mp3 &
ff $A $S -c:a alac alac.m4a &
ff $A $S -c:a flac flac.ogg &
wait
ff -i avc-aac.mp4 -map 0:v -map 0:a -c copy turned0.mp4
ff -display_rotation 90 -i turned0.mp4 -c copy turned.mp4
rm -f meta.txt turned0.mp4
