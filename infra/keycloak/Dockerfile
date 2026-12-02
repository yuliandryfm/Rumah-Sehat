# Image Keycloak kustom Ruang Sehat (A32-T2, ADR-032 butir 11, KEPUTUSAN-791).
#
# Konteks build: infra/keycloak (berkas yang ikut dibatasi .dockerignore). Tiga tahap mengikuti panduan resmi
# "Running Keycloak in a container" [SRC-996]:
#   1. provider: JAR provider (infra/keycloak/providers/rs-wa-otp) dibangun dengan image Maven dan daftar checksum
#      terkunci yang sama dengan langkah verify keycloak-provider (ADR-035). Test provider tidak diulang di sini:
#      verify menjalankannya atas sumber yang sama (scripts/keycloak-provider-check.sh).
#   2. builder: JAR, keycloak.conf, dan tema disalin ke distribusi Keycloak sebelum `kc.sh build`; opsi build
#      (basis data PostgreSQL, endpoint kesehatan) dibakukan di sini.
#   3. akhir: hasil build disalin ke image dasar yang sama; entrypoint `kc.sh`, sehingga staging dan production
#      memakai `start --optimized` (A32-T9/EN-15), sedangkan compose lokal dan keycloak-check ephemeral memakai
#      `start-dev` atas image yang sama (KEPUTUSAN-791).
#
# Kedua image dasar dipin digest. Digest Maven wajib sama dengan scripts/keycloak-provider-check.sh; digest
# Keycloak adalah satu-satunya pin Keycloak di repo (dibaca juga oleh test BFF). Keduanya dijaga
# web/scripts/keycloak-image.test.ts. Tidak ada rahasia, ARG, atau unduhan di luar Maven Central yang diperiksa
# daftar checksum.

FROM maven:3.9.16-eclipse-temurin-21-noble@sha256:99e61abcff91a9b1333463bd8451fb18495d6eba9250ac66a338b518f8278320 AS provider
WORKDIR /build
COPY providers/rs-wa-otp/ ./
# Sama dengan scripts/keycloak-provider-check.sh: settings kosong, variabel lingkungan Maven dibuang, repositori
# lokal kosong, checksum ketat; .mvn/maven.config mengaktifkan daftar checksum SHA-512 failIfMissing.
RUN unset MAVEN_OPTS MAVEN_ARGS MAVEN_CONFIG JAVA_TOOL_OPTIONS \
    && printf '%s' '<settings/>' >/tmp/settings.xml \
    && mvn --batch-mode --no-transfer-progress --strict-checksums -s /tmp/settings.xml -gs /tmp/settings.xml \
      -Dmaven.repo.local=/tmp/repo -Duser.home=/tmp -DskipTests package \
    && cp target/rs-wa-otp-0.1.0.jar /build/rs-wa-otp.jar

FROM quay.io/keycloak/keycloak:26.8.2@sha256:7e66a96e4739239070aeaf72e4c5decf0f7f682cfc725b9f7ea2b336eaba38b3 AS builder
ENV KC_DB=postgres
ENV KC_HEALTH_ENABLED=true
# Milik root dan hanya-baca bagi pengguna keycloak: proses server tidak dapat mengganti provider, konfigurasi, atau
# tema. JAR provider wajib ada sebelum `kc.sh build` [SRC-996].
COPY --from=provider --chmod=644 /build/rs-wa-otp.jar /opt/keycloak/providers/rs-wa-otp.jar
COPY --chmod=644 keycloak.conf /opt/keycloak/conf/keycloak.conf
COPY themes/ruang-sehat /opt/keycloak/themes/ruang-sehat
COPY themes/ruang-sehat-korporat /opt/keycloak/themes/ruang-sehat-korporat
# Direktori providers dan conf juga milik root tanpa izin tulis grup (image dasar memberi grup 0, yaitu grup
# pengguna keycloak, izin tulis): proses server tidak dapat menambah provider atau berkas konfigurasi. Subdirektori
# conf/truststores tetap bawaan (titik pasang CA uji di keycloak-check).
USER root
RUN chmod -R u=rwX,go=rX /opt/keycloak/themes/ruang-sehat /opt/keycloak/themes/ruang-sehat-korporat \
    && chown root:root /opt/keycloak/providers /opt/keycloak/conf \
    && chmod 755 /opt/keycloak/providers /opt/keycloak/conf
USER 1000
RUN /opt/keycloak/bin/kc.sh build

FROM quay.io/keycloak/keycloak:26.8.2@sha256:7e66a96e4739239070aeaf72e4c5decf0f7f682cfc725b9f7ea2b336eaba38b3
COPY --from=builder /opt/keycloak/ /opt/keycloak/
ENTRYPOINT ["/opt/keycloak/bin/kc.sh"]
