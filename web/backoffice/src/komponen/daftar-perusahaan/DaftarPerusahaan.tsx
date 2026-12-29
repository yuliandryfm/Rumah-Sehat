"use client";

import { Alert, Badge, Button, Card, Dialog } from "@rs/ui";
import Link from "next/link";
import { useCallback, useEffect, useId, useMemo, useRef, useState, type SyntheticEvent } from "react";
import { buatKlienDaftarPerusahaan, KODE_CSRF_DITOLAK, type Gagal, type KlienDaftarPerusahaan } from "../../lib/daftar-perusahaan/klien.ts";
import {
  BATAS_ALASAN,
  BATAS_CARI,
  SARINGAN_KOSONG,
  URUTAN_STATUS,
  labelAkunHr,
  labelJumlahHr,
  labelPerubahan,
  labelPeranHr,
  labelStatus,
  nadaStatus,
  periksaAlasan,
  teksKosong,
  type DaftarHr,
  type RiwayatStatus,
  type RingkasanPerusahaan,
  type Saringan,
} from "../../lib/daftar-perusahaan/model.ts";
import { LABEL_ORIGIN, type StatusPerusahaan } from "../../lib/perusahaan/model.ts";
import { formatWib } from "../../lib/verifikasi/model.ts";
import { Halaman } from "../Halaman.tsx";
import { PesananInvoicePerusahaan } from "./PesananInvoicePerusahaan.tsx";
import { MEDIA_PANEL_DI_BAWAH, useFokusPanelDetail } from "../useFokusPanelDetail.ts";
import { PesanGalat } from "../PesanGalat.tsx";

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
      return (
        <Alert variant="warning" title="Perusahaan nonaktif">
          Semua akun HR perusahaan ini ditolak saat masuk atau memakai member area.
        </Alert>
      );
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
 * atau NIB persis, terbaru dulu. Panel: status, sumber, NIB tersamar, waktu, anggota HR (email tersamar; membuka
 * daftar HR dicatat E-05 di server), serta pesanan dan invoice perusahaan (AC1, TD-643). Tanpa NPWP, alamat, telepon,
 * ringkasan, atau hasil peserta (AC1). Otorisasi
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
  const [riwayat, setRiwayat] = useState<RiwayatStatus | null>(null);
  /** Dialog ubah status yang terbuka: penonaktifan atau pengaktifan kembali. */
  const [aksi, setAksi] = useState<"nonaktifkan" | "aktifkan" | null>(null);
  const [alasan, setAlasan] = useState("");
  const [galatAlasan, setGalatAlasan] = useState<string | null>(null);
  const [galatAksi, setGalatAksi] = useState<Gagal | null>(null);
  const [sibuk, setSibuk] = useState(false);
  const [berhasil, setBerhasil] = useState<string | null>(null);
  const idAlasan = `${uid}-alasan`;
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
    setRiwayat(null);
    setBerhasil(null);
    setGalatPanel(null);
    pemicu.current?.focus();
  }, []);

  const terapkan = (s: Saringan) => {
    terbuka.current = null;
    setMemuatHr(false);
    setPilihan(null);
    setHr(null);
    setRiwayat(null);
    setBerhasil(null);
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
    setRiwayat(null);
    setBerhasil(null);
    setGalatPanel(null);
    setMemuatHr(true);
    const [h, r] = await Promise.all([api.daftarHr(p.corporate_client_id), api.riwayatStatus(p.corporate_client_id)]);
    if (terbuka.current !== p.corporate_client_id) return;
    setMemuatHr(false);
    // Riwayat status melengkapi panel; gagal dimuat tidak menghalangi daftar HR.
    if (r.ok) setRiwayat(r.data);
    if (!h.ok) {
      setGalatPanel(h);
      return;
    }
    setHr(h.data);
    // Status terbaru dari server (bisa berubah sejak daftar dimuat).
    setPilihan((lama) => (lama?.corporate_client_id === p.corporate_client_id ? { ...lama, status: h.data.company.status } : lama));
  };

  const bukaAksi = (a: "nonaktifkan" | "aktifkan") => {
    setAlasan("");
    setGalatAlasan(null);
    setGalatAksi(null);
    setBerhasil(null);
    setAksi(a);
  };

  const tutupAksi = () => {
    if (sibuk) return;
    setAksi(null);
  };

  /** Mengirim penonaktifan atau pengaktifan kembali; sukses memperbarui status di panel, daftar, dan riwayat. */
  const kirimAksi = async () => {
    if (pilihan === null || aksi === null) return;
    const salah = periksaAlasan(alasan);
    if (salah !== null) {
      setGalatAlasan(salah);
      return;
    }
    const id = pilihan.corporate_client_id;
    setSibuk(true);
    setGalatAksi(null);
    const h = aksi === "nonaktifkan" ? await api.nonaktifkan(id, alasan.trim()) : await api.aktifkanKembali(id, alasan.trim());
    setSibuk(false);
    if (!h.ok) {
      setGalatAksi(h);
      return;
    }
    const status = h.data.status;
    setAksi(null);
    setBerhasil(
      status === "inactive"
        ? "Perusahaan dinonaktifkan. Semua HR perusahaan ini kini ditolak saat masuk atau memakai member area."
        : "Perusahaan aktif kembali. HR perusahaan ini dapat masuk dan memakai member area lagi.",
    );
    setPilihan((lama) => (lama?.corporate_client_id === id ? { ...lama, status } : lama));
    setItem((lama) => (lama === null ? lama : lama.map((x) => (x.corporate_client_id === id ? { ...x, status } : x))));
    const r = await api.riwayatStatus(id);
    if (r.ok && terbuka.current === id) setRiwayat(r.data);
  };

  // Fokus ke judul panel saat perusahaan lain dibuka (pembaca layar langsung membaca detailnya). Judul dan data
  // pokok perusahaan berasal dari baris daftar, jadi panel langsung siap tanpa menunggu daftar HR. Ponsel (panel di
  // bawah tabel): standar TD-2501 lewat useFokusPanelDetail (gulir ke awal panel lalu fokus, TD-2620); desktop tetap
  // fokus langsung seperti sebelumnya.
  const idPilihan = pilihan?.corporate_client_id;
  const panelRef = useFokusPanelDetail(idPilihan ?? null);
  useEffect(() => {
    if (idPilihan === undefined) return;
    if (typeof window.matchMedia === "function" && window.matchMedia(MEDIA_PANEL_DI_BAWAH).matches) return;
    judulPanel.current?.focus();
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
          Semua perusahaan member, terbaru di atas. Buka perusahaan untuk melihat anggota HR, pesanan, dan invoice-nya. NIB tampil
          tersamar; NPWP, alamat, dan dokumen hanya di Verifikasi perusahaan. Membuka anggota HR suatu perusahaan dicatat di audit log.
          Semua waktu dalam WIB, kecuali jadwal pelaksanaan yang mengikuti zona lokasi.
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
          <PesanGalat galat={galat} />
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
          <section ref={panelRef} aria-label="Detail perusahaan" className="bo-verif-detail">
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
                <PesanGalat galat={galatPanel} />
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
            <PesananInvoicePerusahaan
              key={pilihan.corporate_client_id}
              api={api}
              idPerusahaan={pilihan.corporate_client_id}
              namaPerusahaan={pilihan.legal_name}
            />
            <h3 className="bo-subjudul">Status perusahaan</h3>
            {berhasil === null ? null : (
              <Alert variant="success" title="Status tersimpan">
                {berhasil}
              </Alert>
            )}
            {pilihan.status === "active" ? (
              <>
                <p className="bo-bantu">
                  Menonaktifkan perusahaan langsung menutup akses semua HR perusahaan ini ke member area. Pesanan, tagihan, dan daftar peserta
                  tidak diubah.
                </p>
                <div className="bo-aksi">
                  <Button
                    variant="destructive"
                    onClick={() => {
                      bukaAksi("nonaktifkan");
                    }}
                  >
                    Nonaktifkan perusahaan
                  </Button>
                </div>
              </>
            ) : pilihan.status === "inactive" ? (
              <>
                <p className="bo-bantu">Mengaktifkan kembali membuka lagi akses HR perusahaan ini ke member area.</p>
                <div className="bo-aksi">
                  <Button
                    variant="primary"
                    onClick={() => {
                      bukaAksi("aktifkan");
                    }}
                  >
                    Aktifkan kembali
                  </Button>
                </div>
              </>
            ) : (
              <p className="bo-bantu">Status perusahaan yang belum diverifikasi atau ditolak diubah lewat Verifikasi perusahaan.</p>
            )}
            {riwayat === null || riwayat.items.length === 0 ? null : (
              <>
                <h4 className="bo-subjudul">Riwayat status</h4>
                <ol className="bo-riwayat-status" aria-label={`Riwayat status ${pilihan.legal_name}`}>
                  {riwayat.items.map((i) => (
                    <li key={i.status_change_id}>
                      <span className="bo-riwayat-status__kepala">
                        <Badge tone={nadaStatus(i.to_status)}>{labelPerubahan(i)}</Badge>
                        <span className="bo-sub">{formatWib(i.changed_at)}</span>
                      </span>
                      <span className="bo-riwayat-status__alasan">{i.reason}</span>
                    </li>
                  ))}
                </ol>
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
      {pilihan === null ? null : (
        <Dialog
          open={aksi !== null}
          role={aksi === "nonaktifkan" ? "alertdialog" : "dialog"}
          title={aksi === "nonaktifkan" ? `Nonaktifkan ${pilihan.legal_name}?` : `Aktifkan kembali ${pilihan.legal_name}?`}
          description={
            aksi === "nonaktifkan"
              ? "Semua HR perusahaan ini langsung tidak dapat masuk atau memakai member area, termasuk yang sedang masuk. Pesanan dan tagihan berjalan tidak dibatalkan."
              : "HR perusahaan ini dapat masuk dan memakai member area lagi. Pengaktifan ditolak bila NIB-nya sudah dipakai perusahaan Aktif lain."
          }
          dismissible={!sibuk}
          onClose={tutupAksi}
          actions={
            <>
              <Button variant="secondary" type="button" disabled={sibuk} onClick={tutupAksi}>
                Batal
              </Button>
              <Button
                variant={aksi === "nonaktifkan" ? "destructive" : "primary"}
                type="button"
                loading={sibuk}
                loadingLabel="Menyimpan..."
                onClick={() => void kirimAksi()}
              >
                {aksi === "nonaktifkan" ? "Nonaktifkan" : "Aktifkan kembali"}
              </Button>
            </>
          }
        >
          {galatAksi === null ? null : (
            <Alert variant="danger" title="Status belum diubah">
              <PesanGalat galat={galatAksi} />
            </Alert>
          )}
          <div className="rs-field">
            <label className="rs-field__label" htmlFor={idAlasan}>
              Alasan (wajib)
            </label>
            <textarea
              id={idAlasan}
              className="rs-field__input bo-textarea"
              maxLength={BATAS_ALASAN}
              rows={3}
              value={alasan}
              aria-invalid={galatAlasan === null ? undefined : true}
              aria-describedby={galatAlasan === null ? `${idAlasan}-bantu` : `${idAlasan}-bantu ${idAlasan}-galat`}
              onChange={(e) => {
                setAlasan(e.target.value);
                setGalatAlasan(null);
              }}
            />
            <p className="rs-field__hint" id={`${idAlasan}-bantu`}>
              Tersimpan di riwayat status perusahaan. Tulis dasar keputusan, tanpa data pribadi.
            </p>
            {galatAlasan === null ? null : (
              <p className="rs-field__error" id={`${idAlasan}-galat`}>
                <span aria-hidden="true" className="rs-field__error-icon">
                  !
                </span>
                <span>{galatAlasan}</span>
              </p>
            )}
          </div>
        </Dialog>
      )}
    </Halaman>
  );
}
