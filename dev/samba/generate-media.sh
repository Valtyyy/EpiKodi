#!/usr/bin/env bash
# Generates small but playable movies, episodes and tagged tracks under $1.
# Names deliberately mix the conventions handled by om_core::recognition.
#   generate-media.sh <dir>         set served by the Samba container
#   generate-media.sh <dir> local   other titles, for a local folder source
set -euo pipefail
ROOT="$1"
SET="${2:-samba}"
FONT=/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf
FF=(ffmpeg -nostdin -hide_banner -loglevel error -y)
TMP="$(mktemp -d)"

# video <seconds> <label> <path>
video() {
  local secs=$1 label=$2 out="$ROOT/$3"
  mkdir -p "$(dirname "$out")"
  printf '%s' "$label" >"$TMP/label"
  local codec=(-c:v libx264 -preset ultrafast -crf 34 -pix_fmt yuv420p -c:a aac -b:a 48k)
  [[ $out == *.avi ]] && codec=(-c:v mpeg4 -q:v 12 -c:a libmp3lame -b:a 48k)
  "${FF[@]}" -f lavfi -i "testsrc2=size=640x360:rate=24:duration=$secs" \
    -f lavfi -i "sine=frequency=330:duration=$secs" \
    -vf "drawtext=fontfile=$FONT:textfile=$TMP/label:expansion=none:fontsize=28:fontcolor=white:box=1:boxcolor=black@0.7:boxborderw=10:x=(w-tw)/2:y=20" \
    "${codec[@]}" -shortest "$out"
}

# track <path> <artist> <album> <year> <number> <title>
track() {
  local out="$ROOT/Musique/$1"
  mkdir -p "$(dirname "$out")"
  "${FF[@]}" -f lavfi -i "sine=frequency=$((220 + $5 * 40)):duration=30" \
    -metadata artist="$2" -metadata album_artist="$2" -metadata album="$3" \
    -metadata date="$4" -metadata track="$5" -metadata title="$6" "$out"
}

samba_set() {
# --- Movies (2 min, enough to test seek, resume and the 90 % threshold)
video 120 "Inception (2010)"         "Films/Inception (2010).mkv"
video 120 "The Matrix (1999)"        "Films/The.Matrix.1999.1080p.BluRay.x264.mkv"
video 120 "Interstellar (2014)"      "Films/Interstellar (2014)/movie.mkv"
video 120 "Amélie (2001)"            "Films/Le Fabuleux Destin d'Amélie Poulain (2001).mp4"
video 120 "Parasite (2019)"          "Films/Parasite.2019.MULTi.720p.WEB-DL.x265.mkv"
video 120 "Pulp Fiction (1994)"      "Films/Pulp_Fiction_(1994).avi"
video 120 "Spirited Away (2001)"     "Films/Spirited Away (2001) [1080p].mp4"
video 120 "Blade Runner 2049 (2017)" "Films/Blade Runner 2049 (2017).mkv"
video 120 "Intouchables (2011)"      "Films/Intouchables.2011.FRENCH.BDRip.mkv"
video 120 "The Dark Knight (2008)"   "Films/The Dark Knight (2008).mkv"

# --- Series (45 s per episode), one naming convention per show
for e in 01 02 03; do
  video 45 "Breaking Bad S01E$e" "Séries/Breaking Bad/Season 01/Breaking.Bad.S01E$e.720p.mkv"
  video 45 "Breaking Bad S02E$e" "Séries/Breaking Bad/Season 02/Breaking.Bad.S02E$e.720p.mkv"
  video 45 "Game of Thrones 1x$e" "Séries/Game of Thrones/Game of Thrones 1x$e.mp4"
  video 45 "Kaamelott S01E$e" "Séries/Kaamelott/Saison 1/Episode $e.mkv"
  video 45 "Stranger Things S01E$e" "Séries/Stranger Things (2016)/S01/Stranger.Things.S01E$e.mkv"
done

# --- Music: tagged, in Artist/Album/NN - Title
i=1
for t in "One More Time" "Aerodynamic" "Digital Love" "Harder, Better, Faster, Stronger"; do
  track "Daft Punk/Discovery/0$i - $t.flac" "Daft Punk" "Discovery" 2001 $i "$t"; i=$((i+1))
done
i=1
for t in "Smells Like Teen Spirit" "In Bloom" "Come as You Are" "Breed"; do
  track "Nirvana/Nevermind/0$i - $t.mp3" "Nirvana" "Nevermind" 1991 $i "$t"; i=$((i+1))
done
i=1
for t in "Speak to Me" "Breathe (In the Air)" "On the Run" "Time"; do
  track "Pink Floyd/The Dark Side of the Moon/0$i - $t.ogg" "Pink Floyd" "The Dark Side of the Moon" 1973 $i "$t"; i=$((i+1))
done
i=1
for t in "Formidable" "Papaoutai" "Tous les mêmes"; do
  track "Stromae/Racine carrée/0$i - $t.m4a" "Stromae" "Racine carrée" 2013 $i "$t"; i=$((i+1))
done

}

local_set() {
  video 120 "Fight Club (1999)"        "Films/Fight Club (1999).mkv"
  video 120 "Gladiator (2000)"         "Films/Gladiator.2000.1080p.BluRay.x265.mkv"
  video 120 "Alien (1979)"             "Films/Alien (1979)/movie.mp4"
  video 120 "La Haine (1995)"          "Films/La_Haine_(1995).avi"
  video 120 "Whiplash (2014)"          "Films/Whiplash (2014) [720p].mp4"
  video 120 "Léon (1994)"              "Films/Léon (1994).mkv"

  local e
  for e in 01 02 03; do
    video 45 "Chernobyl S01E$e" "Séries/Chernobyl/Season 01/Chernobyl.S01E$e.1080p.mkv"
    video 45 "Friends 1x$e" "Séries/Friends/Friends 1x$e.mp4"
    video 45 "Lupin S01E$e" "Séries/Lupin/Saison 1/Episode $e.mkv"
  done

  local i=1 t
  for t in "Airbag" "Paranoid Android" "Subterranean Homesick Alien"; do
    track "Radiohead/OK Computer/0$i - $t.flac" "Radiohead" "OK Computer" 1997 $i "$t"; i=$((i+1))
  done
  i=1
  for t in "La femme d'argent" "Sexy Boy" "All I Need"; do
    track "Air/Moon Safari/0$i - $t.mp3" "Air" "Moon Safari" 1998 $i "$t"; i=$((i+1))
  done
  i=1
  for t in "Wanna Be Startin' Somethin'" "Baby Be Mine" "The Girl Is Mine"; do
    track "Michael Jackson/Thriller/0$i - $t.m4a" "Michael Jackson" "Thriller" 1982 $i "$t"; i=$((i+1))
  done
}

case "$SET" in
  samba) samba_set ;;
  local) local_set ;;
  *) echo "unknown set: $SET (samba or local)" >&2; exit 1 ;;
esac

rm -rf "$TMP"
chmod -R a+rX "$ROOT"
find "$ROOT" -type f | sort
