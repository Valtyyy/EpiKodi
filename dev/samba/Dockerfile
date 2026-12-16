# Dev Samba server with generated, TMDB/MusicBrainz-recognizable media.
# Media is produced in its own stage, so ffmpeg stays out of the final image.
FROM debian:bookworm-slim AS media
RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
      ffmpeg fonts-dejavu-core && rm -rf /var/lib/apt/lists/*
COPY generate-media.sh /generate-media.sh
RUN bash /generate-media.sh /data

FROM debian:bookworm-slim
RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
      samba smbclient && rm -rf /var/lib/apt/lists/* \
 && useradd -M -s /usr/sbin/nologin tester \
 && (echo secret; echo secret) | smbpasswd -s -a tester
COPY smb.conf /etc/samba/smb.conf
COPY --from=media /data /data
EXPOSE 445
ENTRYPOINT ["smbd", "--foreground", "--no-process-group", "--debug-stdout"]
