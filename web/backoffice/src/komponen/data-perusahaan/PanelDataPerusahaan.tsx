"use client";

import { Alert, Badge, Button, Card, RingkasPonsel } from "@rs/ui";
import { useCallback, useEffect, useId, useMemo, useState } from "react";
import {
  buatKlienDataPerusahaan,
  KODE_CSRF_DITOLAK,
  KODE_SUDAH_DIPUTUSKAN,
  type Gagal,
  type KlienDataPerusahaan,
} from "../../lib/data-perusahaan/klien.ts";
import {
  LABEL_FIELD_LEGAL,
  LABEL_STATUS_PENGAJUAN,
  ringkasField,
  type DetailPerubahan,
  type FieldLegal,
  type ItemAntreanPerubahan,
} from "../../lib/data-perusahaan/model.ts";
import { LABEL_DOKUMEN_PERUSAHAAN, type AlasanTolakPerusahaan, type DokumenUrl, type JenisDokumen } from "../../lib/perusahaan/model.ts";
import { formatWib } from "../../lib/verifikasi/model.ts";
import { Halaman } from "../Halaman.tsx";
import { useFokusPanelDetail } from "../useFokusPanelDetail.ts";
import { DokumenView } from "../perusahaan/PanelPerusahaan.tsx";
import { FormTetapkanSuperAdmin } from "./FormTetapkanSuperAdmin.tsx";
import { PesanGalat } from "../PesanGalat.tsx";

export interface PanelDataPerusahaanProps {
  readonly csrfToken: string;
  /** Hanya untuk test. */
  readonly klien?: KlienDataPerusahaan;
}

/** Baris pembanding data lama dan baru; hanya field yang diajukan. */
function barisPerubahan(d: DetailPerubahan): readonly { field: FieldLegal; lama: string; baru: string }[] {
  const out: { field: FieldLegal; lama: string; baru: string }[] = [];
  if (d.new_legal_name !== null && d.new_legal_name !== undefined) out.push({ field: "legal_name", lama: d.current_legal_name, baru: d.new_legal_name });
  if (d.new_nib !== null && d.new_nib !== undefined) out.push({ field: "nib", lama: d.current_nib, baru: d.new_nib });
  if (d.new_npwp !== null && d.new_npwp !== undefined) out.push({ field: "npwp", lama: d.current_npwp, baru: d.new_npwp });
  return out;
}

/**
 * Layar "Perubahan data perusahaan" untuk Verifikator (CR-054 paket 2 Bagian B; jawaban pemilik Q3, Q4): antrean
 * pengajuan perubahan nama badan usaha, NIB, dan NPWP dari Super Admin HR (terlama dulu), panel pembanding data lama dan
 * baru beserta dokumen, keputusan setujui/tolak; serta penetapan Super Admin HR bila Super Admin terakhir tidak dapat
 * dihubungi. NIB/NPWP lengkap dan URL dokumen hanya di memori panel dan dibuang saat panel ditutup. Otorisasi dan
 * pemisahan tugas ditegakkan API Rust.
 */
export function PanelDataPerusahaan({ csrfToken, klien }: PanelDataPerusahaanProps) {
  const api = useMemo(() => klien ?? buatKlienDataPerusahaan(csrfToken), [klien, csrfToken]);
  const [item, setItem] = useState<readonly ItemAntreanPerubahan[] | null>(null);
  const [berikut, setBerikut] = useState<string | null>(null);
  const [alasan, setAlasan] = useState<readonly AlasanTolakPerusahaan[]>([]);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [info, setInfo] = useState<string | null>(null);
  const [bukaId, setBukaId] = useState<string | null>(null);
  const [detail, setDetail] = useState<DetailPerubahan | null>(null);
  const [galatPanel, setGalatPanel] = useState<Gagal | null>(null);
  const [dokumenAktif, setDokumenAktif] = useState<{ jenis: JenisDokumen; dok: DokumenUrl } | null>(null);
  const [sibuk, setSibuk] = useState(false);
  const [kodeAlasan, setKodeAlasan] = useState("");
  const [galatIsian, setGalatIsian] = useState<string | null>(null);
  const [terkunci, setTerkunci] = useState(false);
  const [formTetapkan, setFormTetapkan] = useState(false);
  const uid = useId();
  // Panel detail di bawah tabel (ponsel): digulir ke awal dan fokus ke judulnya setelah isi tiba (TD-2501).
  const panelRef = useFokusPanelDetail(detail !== null || galatPanel !== null ? bukaId : null);

  const tutupPanel = useCallback(() => {
    // Data sensitif (NIB/NPWP lengkap, URL dokumen) dibuang dari memori saat panel ditutup.
    setBukaId(null);
    setDetail(null);
    setDokumenAktif(null);
    setGalatPanel(null);
    setKodeAlasan("");
    setGalatIsian(null);
    setTerkunci(false);
  }, []);

  const muat = useCallback(
    async (cursor?: string) => {
      const h = await api.antrean(cursor);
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
    void muat();
    void api.alasanTolak().then((h) => {
      if (h.ok) setAlasan(h.data);
      else setGalat((g) => g ?? h);
    });
  }, [api, muat]);

  if (galat?.status === 403 && galat.kode !== KODE_CSRF_DITOLAK) {
    return (
      <Halaman judul="Perubahan data perusahaan">
        <Alert variant="warning" title="Tidak ada akses">
          Akun Anda tidak memiliki sub-peran Verifikator untuk memeriksa perubahan data perusahaan.
        </Alert>
      </Halaman>
    );
  }

  const buka = async (id: string) => {
    tutupPanel();
    setInfo(null);
    setBukaId(id);
    setSibuk(true);
    const h = await api.detail(id);
    setSibuk(false);
    if (!h.ok) {
      setGalatPanel(h);
      return;
    }
    setDetail(h.data);
  };

  const bukaDokumen = async (jenis: JenisDokumen) => {
    if (bukaId === null) return;
    setSibuk(true);
    const h = await api.dokumenUrl(bukaId, jenis);
    setSibuk(false);
    if (!h.ok) {
      setGalatPanel(h);
      return;
    }
    setGalatPanel(null);
    setDokumenAktif({ jenis, dok: h.data });
  };

  const tanganiGalat = async (g: Gagal) => {
    setGalatPanel(g);
    if (g.kode === KODE_SUDAH_DIPUTUSKAN) {
      setTerkunci(true);
      await muat();
    }
  };

  const setujui = async () => {
    if (bukaId === null) return;
    setSibuk(true);
    const h = await api.setujui(bukaId);
    setSibuk(false);
    if (!h.ok) {
      await tanganiGalat(h);
      return;
    }
    tutupPanel();
    setInfo("Perubahan disetujui. Data perusahaan diperbarui dan semua HR aktif menerima email pemberitahuan.");
    await muat();
  };

  const tolak = async () => {
    if (bukaId === null) return;
    if (kodeAlasan === "") {
      setGalatIsian("Pilih alasan untuk menolak.");
      return;
    }
    setGalatIsian(null);
    setSibuk(true);
    const h = await api.tolak(bukaId, kodeAlasan);
    setSibuk(false);
    if (!h.ok) {
      await tanganiGalat(h);
      return;
    }
    tutupPanel();
    setInfo("Pengajuan ditolak. Data perusahaan tidak berubah; semua HR aktif menerima email beserta alasannya di Profil.");
    await muat();
  };

  const bisaMemutuskan = detail !== null && detail.can_decide && !terkunci;
  const konflik = galatPanel?.kode === KODE_SUDAH_DIPUTUSKAN;

  return (
    <Halaman
      judul="Perubahan data perusahaan"
      bantu={
        <>
          Pengajuan perubahan nama badan usaha, NIB, dan NPWP dari Super Admin HR, urut dari yang terlama. Selama menunggu,
          perusahaan tetap Aktif dan data lama tetap berlaku. NIB, NPWP, dan dokumen hanya di panel detail; setiap pembukaan
          dicatat. Semua waktu dalam WIB.
        </>
      }
    >
      {formTetapkan ? (
        <Card>
          <FormTetapkanSuperAdmin
            api={api}
            onBatal={() => {
              setFormTetapkan(false);
            }}
            onSelesai={(nama) => {
              setFormTetapkan(false);
              setInfo(`Super Admin HR ${nama} ditetapkan. Semua HR aktif perusahaan menerima email pemberitahuan.`);
            }}
          />
        </Card>
      ) : (
        <div className="bo-aksi">
          <Button
            variant="secondary"
            onClick={() => {
              setInfo(null);
              tutupPanel();
              setFormTetapkan(true);
            }}
          >
            Tetapkan Super Admin HR
          </Button>
        </div>
      )}
      {info === null ? null : <Alert variant="success" title={info} />}
      {galat === null ? null : (
        <Alert variant="danger" title="Antrean gagal dimuat">
          <PesanGalat galat={galat} />
        </Alert>
      )}
      <div className="bo-verif">
        <section aria-label="Antrean perubahan data" className="bo-verif-antrean">
          {item === null && galat === null ? (
            <Card loading aria-label="Memuat antrean" />
          ) : item !== null && item.length === 0 ? (
            <Card>
              <h2>Antrean kosong</h2>
              <p>Tidak ada pengajuan perubahan data perusahaan yang menunggu pemeriksaan.</p>
            </Card>
          ) : item === null ? null : (
            <div className="bo-tabel-bungkus">
              <table className="bo-tabel rs-tabel-ringkas">
                <caption className="bo-sr">Antrean perubahan data perusahaan</caption>
                <thead>
                  <tr>
                    <th scope="col" className="rs-kol-lebar">
                      Diajukan (WIB)
                    </th>
                    <th scope="col">Badan usaha</th>
                    <th scope="col" className="rs-kol-lebar">
                      Yang berubah
                    </th>
                    <th scope="col">Aksi</th>
                  </tr>
                </thead>
                <tbody>
                  {item.map((k) => (
                    <tr key={k.legal_change_request_id} aria-selected={k.legal_change_request_id === bukaId}>
                      <td className="rs-kol-lebar">{formatWib(k.submitted_at)}</td>
                      <th scope="row" className="rs-sel-utama">
                        {k.legal_name}
                        <RingkasPonsel
                          butir={[
                            { label: "Yang berubah", nilai: ringkasField(k.changed_fields), penuh: true },
                            { label: "Diajukan", nilai: formatWib(k.submitted_at), penuh: true },
                          ]}
                        />
                      </th>
                      <td className="rs-kol-lebar">{ringkasField(k.changed_fields)}</td>
                      <td>
                        <Button variant="secondary" disabled={sibuk} onClick={() => void buka(k.legal_change_request_id)}>
                          Buka
                          <span className="bo-sr"> pengajuan {k.legal_name}</span>
                        </Button>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
              {berikut === null ? null : (
                <Button variant="secondary" onClick={() => void muat(berikut)}>
                  Muat lebih banyak
                </Button>
              )}
            </div>
          )}
        </section>

        {bukaId === null ? null : (
          <section ref={panelRef} aria-label="Detail pengajuan" className="bo-verif-detail">
            {detail === null && galatPanel === null ? <Card loading aria-label="Memuat detail" /> : null}
            {detail === null ? null : (
              <>
                <div className="bo-judul-baris">
                  <h2>{detail.current_legal_name}</h2>
                  <Badge tone={detail.status === "pending" ? "info" : detail.status === "approved" ? "success" : "neutral"}>
                    {LABEL_STATUS_PENGAJUAN[detail.status]}
                  </Badge>
                </div>
                {detail.submitted_by_related_staff ? (
                  <Alert variant="warning" title="Pemisahan tugas">
                    Email akun Anda sama dengan email HR pengaju. Pengajuan ini harus diputuskan Verifikator lain.
                  </Alert>
                ) : null}
                {detail.nib_in_use_by_active_company ? (
                  <Alert variant="warning" title="NIB baru sudah dipakai perusahaan Aktif lain">
                    Perubahan ini tidak dapat disetujui. Periksa kepemilikan NIB dan tolak dengan alasan yang sesuai.
                  </Alert>
                ) : null}
                {detail.company_status === "active" ? null : (
                  <Alert variant="warning" title="Perusahaan tidak Aktif">
                    Perubahan data hanya dapat disetujui untuk perusahaan Aktif.
                  </Alert>
                )}
                <div className="bo-tabel-bungkus">
                  {/* Ponsel (TD-1701): pola tabel ringkas; nilai lama dan baru berlabel satu baris penuh di bawah nama data,
                      sehingga nomor panjang (NPWP, NIB) tidak terpecah di kolom sempit dan mudah dibandingkan. */}
                  <table className="bo-tabel bo-tabel--banding rs-tabel-ringkas">
                    <caption>Perubahan yang diajukan</caption>
                    <thead>
                      <tr>
                        <th scope="col">Data</th>
                        <th scope="col" className="rs-kol-lebar">
                          Saat ini
                        </th>
                        <th scope="col" className="rs-kol-lebar">
                          Diajukan
                        </th>
                      </tr>
                    </thead>
                    <tbody>
                      {barisPerubahan(detail).map((b) => (
                        <tr key={b.field}>
                          <th scope="row" className="rs-sel-utama">
                            {LABEL_FIELD_LEGAL[b.field]}
                            <RingkasPonsel
                              butir={[
                                { label: "Saat ini", nilai: b.lama, penuh: true },
                                { label: "Diajukan", nilai: <strong>{b.baru}</strong>, penuh: true },
                              ]}
                            />
                          </th>
                          <td className="rs-kol-lebar" data-testid={`lama-${b.field}`}>
                            {b.lama}
                          </td>
                          <td className="rs-kol-lebar" data-testid={`baru-${b.field}`}>
                            <strong>{b.baru}</strong>
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
                <dl className="bo-dl">
                  <dt>Pengaju</dt>
                  <dd>{detail.submitted_by}</dd>
                  <dt>Diajukan</dt>
                  <dd>{formatWib(detail.submitted_at)}</dd>
                  {detail.decided_at === null || detail.decided_at === undefined ? null : (
                    <>
                      <dt>Diputuskan</dt>
                      <dd>{formatWib(detail.decided_at)}</dd>
                    </>
                  )}
                </dl>
                <p className="bo-bantu">
                  Cocokkan data baru dengan dokumen: nama badan usaha dan NIB sesuai dokumen NIB, NPWP sesuai dokumen NPWP.
                  Bila tidak sesuai, tolak dengan alasan yang tepat. Invoice yang sudah terbit tidak berubah.
                </p>
                <h3>Dokumen pendukung (dibuka = dicatat)</h3>
                <ul className="bo-dokumen">
                  {detail.documents.map((jenis) => (
                    <li key={jenis}>
                      <span>{LABEL_DOKUMEN_PERUSAHAAN[jenis]}</span>{" "}
                      <Button variant="secondary" disabled={sibuk} onClick={() => void bukaDokumen(jenis)}>
                        Buka
                        <span className="bo-sr"> {LABEL_DOKUMEN_PERUSAHAAN[jenis]}</span>
                      </Button>
                    </li>
                  ))}
                </ul>
                {dokumenAktif === null ? null : (
                  <DokumenView
                    dok={dokumenAktif.dok}
                    jenis={dokumenAktif.jenis}
                    onKedaluwarsa={() => {
                      setDokumenAktif(null);
                    }}
                  />
                )}
              </>
            )}
            {galatPanel === null ? null : (
              <Alert variant={konflik ? "warning" : "danger"} title={konflik ? "Pengajuan sudah diputuskan" : "Tindakan gagal"}>
                <PesanGalat galat={galatPanel} />
              </Alert>
            )}
            {bisaMemutuskan ? (
              <div className="bo-form">
                <div className="rs-field">
                  <label className="rs-field__label" htmlFor={`${uid}-alasan`}>
                    Alasan penolakan
                  </label>
                  <select
                    id={`${uid}-alasan`}
                    className="rs-field__input"
                    value={kodeAlasan}
                    onChange={(e) => {
                      setKodeAlasan(e.target.value);
                      setGalatIsian(null);
                    }}
                  >
                    <option value="">Pilih alasan</option>
                    {alasan.map((a) => (
                      <option key={a.code} value={a.code}>
                        {a.label}
                      </option>
                    ))}
                  </select>
                </div>
                {galatIsian === null ? null : (
                  <p role="alert" className="rs-field__error">
                    <span aria-hidden="true" className="rs-field__error-icon">
                      !
                    </span>
                    <span>{galatIsian}</span>
                  </p>
                )}
                <div className="bo-aksi">
                  <Button variant="destructive" loading={sibuk} onClick={() => void tolak()}>
                    Tolak
                  </Button>
                  <Button variant="primary" loading={sibuk} disabled={detail.nib_in_use_by_active_company} onClick={() => void setujui()}>
                    Setujui perubahan
                  </Button>
                  <Button variant="text" onClick={tutupPanel}>
                    Tutup
                  </Button>
                </div>
              </div>
            ) : (
              <>
                {detail !== null && detail.status !== "pending" ? (
                  <p className="bo-bantu">Pengajuan ini tidak menunggu keputusan lagi.</p>
                ) : null}
                <div className="bo-aksi">
                  <Button variant="text" onClick={tutupPanel}>
                    Tutup
                  </Button>
                </div>
              </>
            )}
          </section>
        )}
      </div>
    </Halaman>
  );
}
