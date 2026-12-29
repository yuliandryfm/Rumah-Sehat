"use client";

import { RC } from "@rs/api-client";
import { Alert, Badge, Button, Card, Icon, RadioCard, RadioCardGroup, RingkasPonsel } from "@rs/ui";
import Link from "next/link";
import { useCallback, useEffect, useId, useMemo, useRef, useState } from "react";
import { buatKlienIntegrasi, type DetailIntegrasi, type Gagal, type KlienIntegrasi, type StatusPilihan } from "../../lib/integrasi-rekanan/klien.ts";
import { BATAS_ALASAN, KET_STATUS, badgeIntegrasi, galatAlasan, labelArah, labelPesan, lamaSejak, waktuWib } from "../../lib/integrasi-rekanan/model.ts";
import { labelIntegrasi, labelJenis, labelSumber, statusRekanan } from "../../lib/pendaftaran-rekanan/model.ts";
import { Halaman } from "../Halaman.tsx";
import { PesanGalat } from "../PesanGalat.tsx";

export interface DetailIntegrasiRekananProps {
  readonly csrfToken: string;
  readonly partnerId: string;
  /** Hanya untuk test. */
  readonly klien?: KlienIntegrasi;
}

function GalatAlert({ galat, judul }: { readonly galat: Gagal | null; readonly judul: string }) {
  return galat === null ? null : (
    <Alert variant="danger" title={judul}>
      <PesanGalat galat={galat} />
    </Alert>
  );
}

/**
 * Detail integrasi satu rekanan (US-1405 AC1, D-C09): status beserta alasan terakhir, sinkron terakhir berhasil, galat
 * terakhir, 20 galat terbaru tanpa isi pesan, dan ubah status Uji/Aktif/Nonaktif dengan alasan wajib. Terganggu hanya
 * ditetapkan sistem. Otorisasi dan aturan transisi di API Rust.
 */
export function DetailIntegrasiRekanan({ csrfToken, partnerId, klien }: DetailIntegrasiRekananProps) {
  const api = useMemo(() => klien ?? buatKlienIntegrasi(csrfToken), [klien, csrfToken]);
  const [d, setD] = useState<DetailIntegrasi | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [pesan, setPesan] = useState<string | null>(null);
  const [konflik, setKonflik] = useState(false);

  const muat = useCallback(async () => {
    const h = await api.detail(partnerId);
    if (h.ok) {
      setD(h.data);
      setGalat(null);
    } else setGalat(h);
  }, [api, partnerId]);

  useEffect(() => {
    void muat();
  }, [muat]);

  const remah = (
    <>
      <Link href="/integrasi-rekanan" prefetch={false}>
        Pemantauan integrasi
      </Link>
      <Icon name="chevron_right" size={16} />
      <span>{d?.partner.display_name ?? "Rekanan"}</span>
    </>
  );

  if (d === null) {
    return (
      <Halaman judul="Pemantauan integrasi" remah={remah}>
        {galat === null ? <Card loading aria-label="Memuat integrasi rekanan" /> : <GalatAlert galat={galat} judul="Data integrasi gagal dimuat" />}
      </Halaman>
    );
  }

  const p = d.partner;
  const b = badgeIntegrasi(p.integration_status);
  const siklus = statusRekanan(p.lifecycle_status);
  const gagalSejak = lamaSejak(p.failing_since, d.as_of);

  return (
    <Halaman
      judul={p.display_name}
      remah={remah}
      sub={
        <div className="bo-penanda">
          <Badge tone={b.tone}>{`Integrasi ${b.label}`}</Badge>
          <Badge tone={siklus.tone}>{`Rekanan ${siklus.label}`}</Badge>
        </div>
      }
      bantu={`${p.legal_name} · ${labelJenis(p.partner_type)} · ${p.city_name} · ${labelSumber(p.system_source)}`}
    >
      {pesan === null ? null : (
        <Alert variant="success" title="Tersimpan">
          {pesan}
        </Alert>
      )}
      {konflik ? (
        <Alert variant="warning" title="Status sudah berubah">
          Status integrasi rekanan ini diubah oleh admin lain atau oleh sistem sejak halaman dibuka. Status terbaru sudah dimuat; periksa lalu ulangi bila masih
          perlu.
        </Alert>
      ) : null}
      <GalatAlert galat={galat} judul="Data integrasi gagal dimuat ulang" />
      {p.integration_status === "disrupted" ? (
        <Alert variant="warning" title="Integrasi terganggu">
          Tidak ada sinkron yang berhasil selama {String(d.disrupted_after_minutes)} menit sejak galat pertama, sehingga rekanan tidak tampil untuk pasien.
          Status kembali Aktif otomatis setelah sinkron berhasil. Periksa galat terbaru di bawah dan hubungi tim teknis rekanan.
        </Alert>
      ) : null}

      <section className="bo-bagian" aria-labelledby="judul-kesehatan">
        <h2 id="judul-kesehatan">Kesehatan integrasi</h2>
        <Card>
          <dl className="bo-dl bo-dl-integrasi">
            <dt>Status integrasi</dt>
            <dd>
              <Badge tone={b.tone}>{b.label}</Badge>
            </dd>
            <dt>Status berubah</dt>
            <dd className="bo-angka">{waktuWib(p.status_changed_at)}</dd>
            <dt>Alasan perubahan terakhir</dt>
            <dd>{d.status_reason ?? <span className="bo-sub">Tanpa alasan admin (diubah sistem atau belum pernah diubah)</span>}</dd>
            <dt>Sinkron terakhir berhasil</dt>
            <dd className="bo-angka">{waktuWib(p.last_success_at)}</dd>
            <dt>Galat terakhir</dt>
            <dd className="bo-angka">{waktuWib(p.last_failure_at)}</dd>
            <dt>Gagal terus sejak</dt>
            <dd>
              {p.failing_since === null ? (
                <span className="bo-sub">Tidak sedang gagal</span>
              ) : (
                <span className="bo-angka">{`${waktuWib(p.failing_since)} (${gagalSejak ?? "-"})`}</span>
              )}
            </dd>
            <dt>Galat 24 jam terakhir</dt>
            <dd className="bo-angka">{p.error_count_24h}</dd>
          </dl>
        </Card>
      </section>

      <UbahStatus
        key={`${p.integration_status}-${p.status_changed_at}`}
        detail={d}
        api={api}
        onSelesai={(baru, teks) => {
          setD(baru);
          setKonflik(false);
          setPesan(teks);
        }}
        onKonflik={() => {
          setPesan(null);
          setKonflik(true);
          void muat();
        }}
      />

      <section className="bo-bagian" aria-labelledby="judul-galat">
        <h2 id="judul-galat">Galat terbaru</h2>
        <p className="bo-bantu">Paling banyak 20 galat terbaru, pesan masuk dan keluar. Isi pesan tidak disimpan; hanya jenis pesan dan kode galat.</p>
        {d.recent_errors.length === 0 ? (
          <Card>
            <p>Belum ada galat integrasi untuk rekanan ini.</p>
          </Card>
        ) : (
          <div className="bo-tabel-bungkus">
            <table className="bo-tabel rs-tabel-ringkas">
              <caption className="bo-sr">Galat integrasi terbaru</caption>
              <thead>
                <tr>
                  <th scope="col">Waktu</th>
                  <th scope="col" className="rs-kol-lebar">
                    Arah
                  </th>
                  <th scope="col" className="rs-kol-lebar">
                    Jenis pesan
                  </th>
                  <th scope="col">Kode galat</th>
                  <th scope="col" className="bo-kanan rs-kol-lebar">
                    HTTP
                  </th>
                </tr>
              </thead>
              <tbody>
                {d.recent_errors.map((e, i) => (
                  <tr key={`${e.occurred_at}-${String(i)}`}>
                    <td className="bo-angka">{waktuWib(e.occurred_at)}</td>
                    <td className="rs-kol-lebar">{labelArah(e.direction)}</td>
                    <td className="rs-kol-lebar">{labelPesan(e.message_type)}</td>
                    <td className="bo-angka rs-sel-utama">
                      {e.error_code}
                      <RingkasPonsel
                        butir={[
                          { label: "Arah", nilai: labelArah(e.direction) },
                          { label: "HTTP", nilai: <span className="bo-angka">{e.http_status ?? "-"}</span> },
                          { label: "Jenis pesan", nilai: labelPesan(e.message_type), penuh: true },
                        ]}
                      />
                    </td>
                    <td className="bo-kanan bo-angka rs-kol-lebar">{e.http_status ?? "-"}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </section>
    </Halaman>
  );
}

/** Ubah status integrasi dengan alasan wajib (US-1405 AC1, US-1401 AC2). Pilihan dari server (`allowed_statuses`). */
function UbahStatus({
  detail,
  api,
  onSelesai,
  onKonflik,
}: {
  readonly detail: DetailIntegrasi;
  readonly api: KlienIntegrasi;
  readonly onSelesai: (baru: DetailIntegrasi, teks: string) => void;
  readonly onKonflik: () => void;
}) {
  const id = useId();
  const ref = useRef<HTMLTextAreaElement>(null);
  const [pilihan, setPilihan] = useState<StatusPilihan | null>(null);
  const [alasan, setAlasan] = useState("");
  const [gPilihan, setGPilihan] = useState<string | undefined>(undefined);
  const [gAlasan, setGAlasan] = useState<string | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [sibuk, setSibuk] = useState(false);
  const dilihat = detail.partner.integration_status;

  const kirim = async () => {
    if (sibuk) return;
    const gp = pilihan === null ? "Pilih status baru." : undefined;
    const ga = galatAlasan(alasan);
    setGPilihan(gp);
    setGAlasan(ga);
    if (gp !== undefined || ga !== null || pilihan === null) {
      if (ga !== null && gp === undefined) ref.current?.focus();
      return;
    }
    setSibuk(true);
    const h = await api.ubahStatus(detail.partner.partner_id, pilihan, dilihat, alasan.trim());
    setSibuk(false);
    if (h.ok) {
      onSelesai(h.data, `Status integrasi menjadi ${labelIntegrasi(h.data.partner.integration_status)}.`);
      return;
    }
    if (h.status === 422) {
      setGAlasan(h.isian.find((e) => e.field === "reason")?.message ?? null);
      setGPilihan(h.isian.find((e) => e.field === "status")?.message);
      setGalat(h.isian.length === 0 ? h : null);
      return;
    }
    if (h.kode === RC.konflikStatus) {
      onKonflik();
      return;
    }
    setGalat(h);
  };

  return (
    <section className="bo-bagian" aria-labelledby={`${id}-j`}>
      <h2 id={`${id}-j`}>Ubah status integrasi</h2>
      <p className="bo-bantu">
        Ubah menjadi Aktif hanya setelah semua skenario wajib di lingkungan uji lulus. Terganggu ditetapkan sistem, tidak dapat dipilih. Perubahan tercatat di
        jejak audit; teks alasan tidak disalin ke jejak audit.
      </p>
      <Card>
        <div className="bo-form bo-form-sempit">
          <GalatAlert galat={galat} judul="Status belum tersimpan" />
          <RadioCardGroup legend="Status baru" {...(gPilihan === undefined ? {} : { error: gPilihan })}>
            {detail.allowed_statuses.map((s) => (
              <RadioCard
                key={s}
                name={`${id}-status`}
                value={s}
                title={labelIntegrasi(s)}
                description={KET_STATUS[s] ?? ""}
                checked={pilihan === s}
                disabled={sibuk}
                onChange={() => {
                  setPilihan(s);
                  setGPilihan(undefined);
                }}
              />
            ))}
          </RadioCardGroup>
          <div className="rs-field">
            <label className="rs-field__label" htmlFor={`${id}-a`}>
              Alasan (wajib)
            </label>
            <textarea
              id={`${id}-a`}
              ref={ref}
              className="rs-field__input bo-textarea"
              rows={3}
              maxLength={BATAS_ALASAN}
              value={alasan}
              disabled={sibuk}
              aria-invalid={gAlasan === null ? undefined : true}
              aria-describedby={gAlasan === null ? `${id}-h` : `${id}-h ${id}-e`}
              onChange={(e) => {
                setAlasan(e.target.value);
                setGAlasan(null);
              }}
            />
            <p className="rs-field__hint" id={`${id}-h`}>
              Misalnya hasil uji skenario atau alasan penghentian. Paling banyak {BATAS_ALASAN} karakter.
            </p>
            {gAlasan === null ? null : (
              <p className="rs-field__error" id={`${id}-e`}>
                <span aria-hidden="true" className="rs-field__error-icon">
                  !
                </span>
                <span>{gAlasan}</span>
              </p>
            )}
          </div>
          <div className="bo-tombol-baris">
            <Button type="button" loading={sibuk} loadingLabel="Menyimpan..." onClick={() => void kirim()}>
              Simpan status
            </Button>
          </div>
        </div>
      </Card>
    </section>
  );
}
