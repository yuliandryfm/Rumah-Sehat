"use client";

import { Alert, Badge, Button, Card } from "@rs/ui";
import Link from "next/link";
import { useCallback, useEffect, useId, useMemo, useRef, useState, type SyntheticEvent } from "react";
import { buatKlienDaftarPerusahaan, KODE_CSRF_DITOLAK, type Gagal, type KlienDaftarPerusahaan } from "../../lib/daftar-perusahaan/klien.ts";
import {
  BATAS_CARI,
  SARINGAN_KOSONG,
  URUTAN_STATUS,
  labelAkunHr,
  labelJumlahHr,
  labelPeranHr,
  labelStatus,
  nadaStatus,
  teksKosong,
  type DaftarHr,
  type RingkasanPerusahaan,
  type Saringan,
} from "../../lib/daftar-perusahaan/model.ts";
import { LABEL_ORIGIN, type StatusPerusahaan } from "../../lib/perusahaan/model.ts";
import { formatWib } from "../../lib/verifikasi/model.ts";
import { Halaman } from "../Halaman.tsx";

export interface DaftarPerusahaanProps {
  readonly csrfToken: string;
  /** Hanya untuk test. */
  readonly klien?: KlienDaftarPerusahaan;
}

/** Petunjuk langkah berikutnya menurut status perusahaan di panel (tanpa aksi yang belum tersedia). */
function PetunjukStatus({ p, hr }: { p: RingkasanPerusahaan; hr: DaftarHr | null }) {
  switch (p.status) {
    case "pending_verification":
      return (
        <p className="bo-bantu">
          Pengajuan menunggu pemeriksaan. Periksa dokumen dan putuskan di{" "}
          <Link href="/verifikasi-perusahaan" prefetch={false}>
            Verifikasi perusahaan
          </Link>
          .
        </p>
      );
    case "rejected":
      return <p className="bo-bantu">Pengajuan ditolak. HR dapat memperbaiki data lalu mengajukan ulang; pengajuan ulang masuk antrean verifikasi.</p>;
    case "inactive":
      return <p className="bo-bantu">Perusahaan nonaktif: semua akun HR perusahaan ini ditolak saat masuk atau memakai member area.</p>;
    case "active":
      return hr !== null && hr.members.length > 0 && hr.active_super_admins === 0 ? (
        <Alert variant="warning" title="Belum ada Super Admin HR aktif">
          Perusahaan ini tidak punya Super Admin HR yang dapat mengundang HR atau mengubah data perusahaan. Bila diminta perusahaan
          dengan bukti kewenangan, tetapkan lewat{" "}
          <Link href="/perubahan-data-perusahaan" prefetch={false}>
            Perubahan data perusahaan
          </Link>
          .
        </Alert>
      ) : null;
  }
}

/**
 * Daftar perusahaan untuk Verifikator (US-1916 bagian K1, wireframe C13 bagian 3): saring status, cari nama badan usaha
 * atau NIB persis, terbaru dulu. Panel: status, sumber, NIB tersamar, waktu, dan anggota HR (email tersamar; membuka
 * daftar HR dicatat E-05 di server). Tanpa NPWP, alamat, telepon, ringkasan, atau hasil peserta (AC1). Otorisasi
 * (hanya Verifikator) tetap di API Rust; 403 menampilkan layar tanpa akses (AC3).
 */
export function DaftarPerusahaan({ csrfToken, klien }: DaftarPerusahaanProps) {
  const api = useMemo(() => klien ?? buatKlienDaftarPerusahaan(csrfToken), [klien, csrfToken]);
  const uid = useId();
  const [isian, setIsian] = useState<Saringan>(SARINGAN_KOSONG);
  const [terapan, setTerapan] = useState<Saringan>(SARINGAN_KOSONG);
  const [item, setItem] = useState<readonly RingkasanPerusahaan[] | null>(null);
  const [berikut, setBerikut] = useState<string | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [memuat, setMemuat] = useState(false);
  const [pilihan, setPilihan] = useState<RingkasanPerusahaan | null>(null);
  const [hr, setHr] = useState<DaftarHr | null>(null);
  const [galatPanel, setGalatPanel] = useState<Gagal | null>(null);
  const [memuatHr, setMemuatHr] = useState(false);
  const pemicu = useRef<HTMLButtonElement | null>(null);
  const judulPanel = useRef<HTMLHeadingElement | null>(null);
  const urutan = useRef(0);
  /** Perusahaan yang panelnya terakhir dibuka; jawaban daftar HR untuk perusahaan lain diabaikan. */
  const terbuka = useRef<string | null>(null);

  const muat = useCallback(
    async (s: Saringan, cursor?: string): Promise<void> => {
      const nomor = ++urutan.current;
      setMemuat(true);
      const h = await api.daftar(s, cursor);
      // Jawaban saringan lama yang datang terlambat diabaikan.
      if (nomor !== urutan.current) return;
      setMemuat(false);
      if (!h.ok) {
        setGalat(h);
        if (cursor === undefined) setItem(null);
        return;
      }
      setGalat(null);
      setItem((lama) => (cursor === undefined || lama === null ? h.data.items : [...lama, ...h.data.items]));
      setBerikut(h.data.hasMore ? h.data.nextCursor : null);
    },
    [api],
  );

  useEffect(() => {
    void muat(terapan);
  }, [muat, terapan]);

  const tutup = useCallback(() => {
    // Data HR (nama, email tersamar) dibuang dari memori saat panel ditutup.
    terbuka.current = null;
    setMemuatHr(false);
    setPilihan(null);
    setHr(null);
    setGalatPanel(null);
    pemicu.current?.focus();
  }, []);

  const terapkan = (s: Saringan) => {
    terbuka.current = null;
    setMemuatHr(false);
    setPilihan(null);
    setHr(null);
    setGalatPanel(null);
    setTerapan({ status: s.status, q: s.q.trim() });
  };

  const cari = (e: SyntheticEvent<HTMLFormElement>) => {
    e.preventDefault();
    terapkan(isian);
  };

  const buka = async (p: RingkasanPerusahaan, tombol: HTMLButtonElement) => {
    pemicu.current = tombol;
    terbuka.current = p.corporate_client_id;
    setPilihan(p);
    setHr(null);
    setGalatPanel(null);
    setMemuatHr(true);
    const h = await api.daftarHr(p.corporate_client_id);
    if (terbuka.current !== p.corporate_client_id) return;
    setMemuatHr(false);
    if (!h.ok) {
      setGalatPanel(h);
      return;
    }
    setHr(h.data);
    // Status terbaru dari server (bisa berubah sejak daftar dimuat).
    setPilihan((lama) => (lama?.corporate_client_id === p.corporate_client_id ? { ...lama, status: h.data.company.status } : lama));
  };

  // Fokus ke judul panel saat perusahaan lain dibuka (pembaca layar langsung membaca detailnya).
  const idPilihan = pilihan?.corporate_client_id;
  useEffect(() => {
    if (idPilihan !== undefined) judulPanel.current?.focus();
  }, [idPilihan]);

  if (galat?.status === 403 && galat.kode !== KODE_CSRF_DITOLAK) {
    return (
      <Halaman judul="Daftar perusahaan">
        <Alert variant="warning" title="Tidak ada akses">
          Akun Anda tidak memiliki sub-peran Verifikator untuk melihat daftar perusahaan.
        </Alert>
      </Halaman>
    );
  }

  const kosong = teksKosong(terapan);

  return (
    <Halaman
      judul="Daftar perusahaan"
      bantu={
        <>
          Semua perusahaan member, terbaru di atas. NIB tampil tersamar; NPWP, alamat, dan dokumen hanya di Verifikasi perusahaan. Membuka
          anggota HR suatu perusahaan dicatat di audit log. Semua waktu dalam WIB.
        </>
      }
    >
      <form onSubmit={cari} aria-label="Saring daftar perusahaan" role="search" noValidate>
        <div className="bo-filter-baris">
          <div className="rs-field bo-filter">
            <label className="rs-field__label" htmlFor={`${uid}-status`}>
              Status
            </label>
            <select
              id={`${uid}-status`}
              className="rs-field__input"
              value={isian.status}
              onChange={(e) => {
                const s = { ...isian, status: e.target.value as StatusPerusahaan | "" };
                setIsian(s);
                terapkan(s);
              }}
            >
              <option value="">Semua status</option>
              {URUTAN_STATUS.map((s) => (
                <option key={s} value={s}>
                  {labelStatus(s)}
                </option>
              ))}
            </select>
          </div>
          <div className="rs-field bo-filter bo-filter--lebar">
            <label className="rs-field__label" htmlFor={`${uid}-cari`}>
              Nama badan usaha atau NIB
            </label>
            <input
              id={`${uid}-cari`}
              className="rs-field__input"
              type="search"
              maxLength={BATAS_CARI}
              autoComplete="off"
              value={isian.q}
              onChange={(e) => {
                setIsian({ ...isian, q: e.target.value });
              }}
            />
          </div>
          <div className="bo-aksi">
            <Button type="submit" variant="primary" loading={memuat && item === null}>
              Cari
            </Button>
            <Button
              type="button"
              variant="secondary"
              onClick={() => {
                setIsian(SARINGAN_KOSONG);
                terapkan(SARINGAN_KOSONG);
              }}
            >
              Atur ulang
            </Button>
          </div>
        </div>
      </form>
      {galat === null ? null : (
        <Alert variant="danger" title="Daftar perusahaan gagal dimuat">
          {galat.pesan}
        </Alert>
      )}
      <div className="bo-verif">
        <section aria-label="Daftar perusahaan" className="bo-verif-antrean">
          {item === null && galat === null ? (
            <Card loading aria-label="Memuat daftar perusahaan" />
          ) : item !== null && item.length === 0 ? (
            <Card>
              <h2>{kosong.judul}</h2>
              <p>{kosong.isi}</p>
            </Card>
          ) : item === null ? null : (
            <div className="bo-tabel-bungkus">
              <table className="bo-tabel bo-tabel--perusahaan">
                <caption className="bo-sr">Daftar perusahaan, terbaru lebih dulu</caption>
                <thead>
                  <tr>
                    <th scope="col">Badan usaha</th>
                    <th scope="col">Status</th>
                    <th scope="col" className="bo-dp-opsional">
                      Sumber
                    </th>
                    <th scope="col" className="bo-dp-opsional">
                      Anggota HR
                    </th>
                    <th scope="col" className="bo-dp-opsional">
                      Terdaftar (WIB)
                    </th>
                    <th scope="col">Aksi</th>
                  </tr>
                </thead>
                <tbody>
                  {item.map((p) => (
                    <tr key={p.corporate_client_id} aria-selected={p.corporate_client_id === pilihan?.corporate_client_id}>
                      <th scope="row">
                        {p.legal_name}
                        <span className="bo-sub">
                          NIB <span className="bo-dp-utuh">{p.nib_masked}</span>
                        </span>
                        <span className="bo-sub bo-dp-ponsel">
                          {LABEL_ORIGIN[p.origin]} · {labelJumlahHr(p.hr_member_count)}
                        </span>
                      </th>
                      <td>
                        <Badge tone={nadaStatus(p.status)}>{labelStatus(p.status)}</Badge>
                      </td>
                      <td className="bo-dp-opsional">{LABEL_ORIGIN[p.origin]}</td>
                      <td className="bo-dp-opsional bo-angka">{labelJumlahHr(p.hr_member_count)}</td>
                      <td className="bo-dp-opsional">{formatWib(p.created_at)}</td>
                      <td>
                        <Button
                          variant="secondary"
                          aria-label={`Buka ${p.legal_name}`}
                          onClick={(e) => {
                            void buka(p, e.currentTarget);
                          }}
                        >
                          Buka
                        </Button>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
              {berikut === null ? null : (
                <Button variant="secondary" loading={memuat} onClick={() => void muat(terapan, berikut)}>
                  Muat lebih banyak
                </Button>
              )}
            </div>
          )}
        </section>

        {pilihan === null ? null : (
          <section aria-label="Detail perusahaan" className="bo-verif-detail">
            <div className="bo-judul-baris">
              <h2 ref={judulPanel} tabIndex={-1}>
                {pilihan.legal_name}
              </h2>
              <Badge tone={nadaStatus(pilihan.status)}>{labelStatus(pilihan.status)}</Badge>
            </div>
            <dl className="bo-dl">
              <dt>NIB</dt>
              <dd>{pilihan.nib_masked}</dd>
              <dt>Sumber</dt>
              <dd>{LABEL_ORIGIN[pilihan.origin]}</dd>
              <dt>Terdaftar</dt>
              <dd>{formatWib(pilihan.created_at)}</dd>
              <dt>Pengajuan terakhir</dt>
              <dd>{formatWib(pilihan.submitted_at)}</dd>
            </dl>
            <PetunjukStatus p={pilihan} hr={hr} />
            <h3 className="bo-subjudul">Anggota HR</h3>
            {memuatHr ? <Card loading aria-label="Memuat anggota HR" /> : null}
            {galatPanel === null ? null : (
              <Alert variant="danger" title="Anggota HR gagal dimuat">
                {galatPanel.pesan}
              </Alert>
            )}
            {hr === null ? null : hr.members.length === 0 ? (
              <p className="bo-bantu">Belum ada anggota HR.</p>
            ) : (
              <>
                <p className="bo-bantu">
                  {String(hr.members.length)} HR, {String(hr.active_super_admins)} Super Admin HR aktif. Email tampil tersamar.
                </p>
                <div className="bo-tabel-bungkus">
                  <table className="bo-tabel bo-tabel--hr">
                    <caption className="bo-sr">Anggota HR {pilihan.legal_name}</caption>
                    <thead>
                      <tr>
                        <th scope="col">Nama dan email</th>
                        <th scope="col">Peran</th>
                        <th scope="col">Akun</th>
                      </tr>
                    </thead>
                    <tbody>
                      {hr.members.map((m) => (
                        <tr key={m.corporate_member_id}>
                          <th scope="row">
                            {m.display_name}
                            <span className="bo-sub bo-dp-utuh">{m.email_masked}</span>
                          </th>
                          <td>
                            {m.role === "super_admin" ? <Badge tone="info">{labelPeranHr(m)}</Badge> : labelPeranHr(m)}
                          </td>
                          <td>{m.account_active ? labelAkunHr(m) : <Badge tone="neutral">{labelAkunHr(m)}</Badge>}</td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              </>
            )}
            <div className="bo-aksi">
              <Button variant="text" onClick={tutup}>
                Tutup
              </Button>
            </div>
          </section>
        )}
      </div>
    </Halaman>
  );
}
