# Image Keycloak kustom Ruang Sehat (A32-T2, ADR-032 butir 11, KEPUTUSAN-791, KEPUTUSAN-792).
#
# Konteks build: infra/keycloak (berkas yang ikut dibatasi .dockerignore). Tiga tahap mengikuti panduan resmi
# "Running Keycloak in a container" [SRC-996]:
#   1. provider: JAR provider (infra/keycloak/providers/rs-wa-otp) dibangun dengan image Maven dan daftar checksum
#      terkunci yang sama dengan langkah verify keycloak-provider (ADR-035). Test provider tidak diulang di sini:
#      verify menjalankannya atas sumber yang sama (scripts/keycloak-provider-check.sh).
#   2. builder: JAR, keycloak.conf, dan tema disalin ke distribusi Keycloak sebelum `kc.sh build`; opsi build
#      (basis data PostgreSQL, endpoint kesehatan) dibakukan di sini; sesudah build seluruh distribusi kecuali data/
#      dikunci (milik root, tanpa izin tulis grup dan lainnya).
#   3. akhir: hasil build disalin ke image dasar yang sama; entrypoint `kc.sh`. Image terkunci hanya dapat dijalankan
#      `start --optimized` (start-dev menulis ulang lib/quarkus): compose lokal dan keycloak-check ephemeral memakai
#      itu dengan HTTP dan hostname-strict=false dari argumen, tidak dibakukan di sini (KEPUTUSAN-792). Opsi runtime
#      staging dan production direncanakan di A32-T9/EN-15 (TD-171).
#
# Kedua image dasar dipin digest. Digest Maven wajib sama dengan scripts/keycloak-provider-check.sh; digest
# Keycloak adalah satu-satunya pin Keycloak di repo (dibaca juga oleh test BFF). Keduanya dijaga
# web/scripts/keycloak-image.test.ts. Tidak ada rahasia, ARG, atau unduhan di luar Maven Central (lewat mirror
# Google ber-ID central, KEPUTUSAN-861) yang diperiksa daftar checksum.

FROM maven:3.9.16-eclipse-temurin-21-noble@sha256:99e61abcff91a9b1333463bd8451fb18495d6eba9250ac66a338b518f8278320 AS provider
WORKDIR /build
COPY providers/rs-wa-otp/ ./
# Sama dengan scripts/keycloak-provider-check.sh: settings hanya berisi mirror Google Maven Central ber-ID central
# (KEPUTUSAN-861, amandemen ADR-035; ID central mempertahankan ikatan ke checksums-central.sha512) dan mirror
# blocked=true untuk repositori eksternal lain (KEPUTUSAN-865), variabel
# lingkungan Maven dibuang, repositori lokal kosong, checksum ketat; .mvn/maven.config mengaktifkan daftar checksum
# SHA-512 failIfMissing.
RUN unset MAVEN_OPTS MAVEN_ARGS MAVEN_CONFIG JAVA_TOOL_OPTIONS \
    && printf '%s' '<settings><mirrors><mirror><id>central</id><mirrorOf>central</mirrorOf><url>https://maven-central.storage-download.googleapis.com/maven2/</url></mirror><mirror><id>blocked-external</id><mirrorOf>external:*,!central</mirrorOf><url>http://0.0.0.0/</url><blocked>true</blocked></mirror></mirrors></settings>' >/tmp/settings.xml \
    && mvn --batch-mode --no-transfer-progress --strict-checksums -s /tmp/settings.xml -gs /tmp/settings.xml \
      -Dmaven.repo.local=/tmp/repo -Duser.home=/tmp -DskipTests package \
    && cp target/rs-wa-otp-0.1.0.jar /build/rs-wa-otp.jar

FROM quay.io/keycloak/keycloak:26.8.2@sha256:7e66a96e4739239070aeaf72e4c5decf0f7f682cfc725b9f7ea2b336eaba38b3 AS builder
ENV KC_DB=postgres
ENV KC_HEALTH_ENABLED=true
# JAR provider wajib ada sebelum `kc.sh build` [SRC-996].
COPY --from=provider /build/rs-wa-otp.jar /opt/keycloak/providers/rs-wa-otp.jar
COPY keycloak.conf /opt/keycloak/conf/keycloak.conf
COPY themes/ruang-sehat /opt/keycloak/themes/ruang-sehat
COPY themes/ruang-sehat-korporat /opt/keycloak/themes/ruang-sehat-korporat
COPY themes/ruang-sehat-pasien /opt/keycloak/themes/ruang-sehat-pasien
COPY themes/ruang-sehat-admin /opt/keycloak/themes/ruang-sehat-admin
RUN /opt/keycloak/bin/kc.sh build
# Sesudah build, seluruh /opt/keycloak kecuali data/ menjadi milik root tanpa izin tulis grup dan lainnya. Image dasar
# memberi uid 1000 dan grup 0 (pengguna keycloak) izin tulis atas seluruh distribusi (chown 1000:0, chmod -R g+rwX);
# di sini pengguna keycloak tidak dapat mengubah, mengganti nama, atau menambah berkas di providers, conf, themes,
# lib (termasuk hasil augmentasi lib/quarkus), atau bin. data/ tetap dapat ditulis uid 1000 (basis data dev-file,
# berkas sementara). Tahap akhir menyalin kepemilikan dan mode ini apa adanya (diperiksa keycloak-check).
USER root
RUN chown -R root:root /opt/keycloak \
    && chmod -R go-w /opt/keycloak \
    && chown -R 1000:0 /opt/keycloak/data \
    && chmod -R u+rwX,g+rwX /opt/keycloak/data

FROM quay.io/keycloak/keycloak:26.8.2@sha256:7e66a96e4739239070aeaf72e4c5decf0f7f682cfc725b9f7ea2b336eaba38b3
COPY --from=builder /opt/keycloak/ /opt/keycloak/
# COPY mempertahankan kepemilikan isi, tetapi direktori tujuan /opt/keycloak tetap milik uid 1000 dari image dasar.
USER root
RUN chown root:root /opt/keycloak && chmod 755 /opt/keycloak
USER 1000
ENTRYPOINT ["/opt/keycloak/bin/kc.sh"]
