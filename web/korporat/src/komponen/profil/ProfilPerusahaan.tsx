"use client";

import { Alert, Icon, PageHeader, Skeleton, StatusBadge } from "@rs/ui";
import Link from "next/link";
import { useEffect, useMemo, useState } from "react";
import { buatKlienProfil, type Gagal, type KlienProfil, type ProfilPerusahaan as Profil } from "../../lib/profil/klien.ts";
import {
  belumAktif,
  teksAktifKosong,
  hitungDokumenTersimpan,
  labelAsal,
  labelJenisDokumen,
  labelStatusPerusahaan,
  tampilNpwpTersamar,
} from "../../lib/profil/model.ts";
import { formatWib } from "../../lib/verifikasi/model.ts";
import { GalatAkses, adalahGalatAkses } from "../hr/GalatAkses.tsx";
import { KepalaHero } from "../KepalaHero.tsx";

export interface ProfilPerusahaanProps {
  readonly csrfToken: string;
  /** Hanya untuk test. */
  readonly klien?: KlienProfil;
  readonly arahkan?: (url: string) => void;
}

/**
 * Halaman Profil perusahaan (CR-054 paket 1, hanya baca): data perusahaan yang tercatat saat pendaftaran dan
 * verifikasi, status dan sejak kapan Aktif, dokumen verifikasi (jenis dan waktu unggah, tanpa unduhan), serta jumlah
 * HR aktif. NPWP selalu tersamar dari server. Ubah data perusahaan belum tersedia (menunggu keputusan pemilik soal
 * peran Super Admin HR, KEPUTUSAN-1473). Isolasi data perusahaan ditegakkan API Rust (ADR-028), bukan layar ini.
 */
export function ProfilPerusahaan({ csrfToken, klien, arahkan }: ProfilPerusahaanProps) {
  const api = useMemo(() => klien ?? buatKlienProfil(csrfToken), [klien, csrfToken]);
  const [profil, setProfil] = useState<Profil | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);

  useEffect(() => {
    void (async () => {
      const h = await api.profil();
      if (h.ok) setProfil(h.data);
      else setGalat(h);
    })();
  }, [api]);

  if (adalahGalatAkses(galat)) return <GalatAkses galat={galat} {...(arahkan === undefined ? {} : { arahkan })} />;

  return (
    <section aria-labelledby="judul-profil" className="kp-halaman">
      <KepalaHero ilustrasi="verifikasi">
        <PageHeader
          title="Profil perusahaan"
          titleId="judul-profil"
          description="Data perusahaan Anda yang tercatat di Ruang Sehat."
        />
      </KepalaHero>
      {galat === null ? null : (
        <Alert variant="danger" title="Profil perusahaan tidak dapat dimuat">
          {galat.pesan}
        </Alert>
      )}
      {profil === null && galat === null ? <Skeleton lines={6} /> : null}
      {profil === null ? null : <IsiProfil p={profil} />}
    </section>
  );
}

function IsiProfil({ p }: { readonly p: Profil }) {
  const status = labelStatusPerusahaan(p.status);
  const tersimpan = hitungDokumenTersimpan(p.documents);
  const npwpTampil = tampilNpwpTersamar(p.npwp_masked);
  const ekorNpwp = p.npwp_masked.slice(-4);
  return (
    <>
      {belumAktif(p) ? (
        <Alert variant="info" title="Perusahaan Anda belum aktif">
          Status pemeriksaan, alasan penolakan, dan perbaikan data ada di halaman Status verifikasi.{" "}
          <Link href="/verifikasi" prefetch={false}>
            Lihat status verifikasi
          </Link>
        </Alert>
      ) : null}
      <div className="kp-dua-kolom">
        <div className="kp-kolom">
          <section aria-labelledby="judul-data-perusahaan" className="kp-panel">
            <h2 id="judul-data-perusahaan">Data perusahaan</h2>
            <dl className="kp-profil">
              <dt>Nama badan usaha</dt>
              <dd className="kp-profil__utama">{p.legal_name}</dd>
              <dt>NIB</dt>
              <dd className="kp-angka">{p.nib}</dd>
              <dt>NPWP</dt>
              <dd className="kp-angka">
                <span aria-hidden="true">{npwpTampil}</span>
                <span className="rs-sr-only">{`Tersamar, berakhiran ${ekorNpwp}`}</span>
              </dd>
              <dt>Alamat kantor</dt>
              <dd>{p.office_address}</dd>
              <dt>Telepon kantor</dt>
              <dd className="kp-angka">{p.office_phone}</dd>
            </dl>
            <p className="kp-catatan">
              Data ini diisi saat pendaftaran dan diperiksa tim Ruang Sehat. NPWP ditampilkan tersamar. Perubahan data
              perusahaan belum dapat dilakukan dari member area.
            </p>
          </section>
          <section aria-labelledby="judul-dokumen-profil" className="kp-panel">
            <h2 id="judul-dokumen-profil">Dokumen verifikasi</h2>
            <p className="kp-catatan">
              {tersimpan === 0
                ? "Belum ada dokumen verifikasi yang tersimpan di Ruang Sehat."
                : `${String(tersimpan)} dari ${String(p.documents.length)} dokumen tersimpan.`}
            </p>
            <ul className="kp-profil-dokumen" aria-label="Dokumen verifikasi perusahaan">
              {p.documents.map((d) => {
                const ada = d.uploaded_at !== null && d.uploaded_at !== undefined;
                return (
                  <li key={d.kind} className="kp-profil-dokumen__butir" data-ada={ada ? "ya" : "tidak"}>
                    <span className="kp-profil-dokumen__ikon">
                      <Icon name="description" />
                    </span>
                    <span className="kp-profil-dokumen__teks">
                      <span className="kp-profil-dokumen__nama">{labelJenisDokumen(d)}</span>
                      <span className="kp-profil-dokumen__meta">
                        {ada ? `Diunggah ${formatWib(d.uploaded_at)}` : "Tidak tersimpan"}
                      </span>
                    </span>
                  </li>
                );
              })}
            </ul>
          </section>
        </div>
        <div className="kp-kolom">
          <section aria-labelledby="judul-status-profil" className="kp-panel">
            <h2 id="judul-status-profil">Status perusahaan</h2>
            <p>
              <StatusBadge tone={status.tone} label={status.label} />
            </p>
            <dl className="kp-profil kp-profil--rapat">
              <dt>Aktif sejak</dt>
              <dd>{p.active_since === null || p.active_since === undefined ? <span className="kp-tanpa-nilai">{teksAktifKosong(p)}</span> : formatWib(p.active_since)}</dd>
              <dt>Pendaftaran</dt>
              <dd>{labelAsal(p.registration_origin)}</dd>
              <dt>Pengajuan terakhir</dt>
              <dd>{formatWib(p.submitted_at)}</dd>
            </dl>
          </section>
          <section aria-labelledby="judul-tim-profil" className="kp-panel">
            <h2 id="judul-tim-profil">Tim HR</h2>
            <p className="kp-profil-angka">
              <span className="kp-profil-angka__nilai">{String(p.hr_active_count)}</span>
              <span className="kp-profil-angka__satuan">HR aktif</span>
            </p>
            <p className="kp-catatan">Undangan yang belum diaktivasi tidak dihitung.</p>
            {belumAktif(p) ? null : (
              <Link className="kp-ubin__tautan" href="/kelola-hr" prefetch={false}>
                Kelola Tim HR
                <Icon name="chevron_right" size={16} />
              </Link>
            )}
          </section>
        </div>
      </div>
    </>
  );
}
