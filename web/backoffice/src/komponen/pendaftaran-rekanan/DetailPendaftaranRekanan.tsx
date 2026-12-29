"use client";

import { Alert, Badge, Button, Card, Dialog, Icon } from "@rs/ui";
import Link from "next/link";
import { useRouter } from "next/navigation";
import { useCallback, useEffect, useId, useMemo, useState } from "react";
import { RC } from "@rs/api-client";
import { buatKlienPendaftaranRekanan, type DetailPendaftaran, type Gagal, type Hasil, type KlienPendaftaranRekanan } from "../../lib/pendaftaran-rekanan/klien.ts";
import {
  BATAS,
  dokumenKedaluwarsa,
  formatTanggal,
  hariIniWib,
  labelIntegrasi,
  labelJenis,
  labelSumber,
  labelZona,
  statusDokumen,
  statusRekanan,
} from "../../lib/pendaftaran-rekanan/model.ts";
import { formatWib } from "../../lib/verifikasi/model.ts";
import { Halaman } from "../Halaman.tsx";
import { DialogAlasan } from "./DialogAlasan.tsx";
import { SyaratTampil } from "./SyaratTampil.tsx";
import { PesanGalat } from "../PesanGalat.tsx";
import { perluMasukLagi, type GalatTampil } from "../../lib/sesi.ts";

export interface DetailPendaftaranRekananProps {
  readonly csrfToken: string;
  readonly partnerId: string;
  /** Baru saja didaftarkan (dari `?baru=1`): tampilkan konfirmasi. */
  readonly baru?: boolean;
  /** Data baru saja diubah (dari `?diubah=1`, TD-656): tampilkan konfirmasi. */
  readonly diubah?: boolean;
  /** Perubahan itu mengembalikan dokumen izin ke Menunggu pemeriksaan (dari `?periksa_ulang=1`, KEPUTUSAN-1824). */
  readonly periksaUlang?: boolean;
  /** Perubahan itu mengembalikan rekanan Aktif ke Menunggu verifikasi (dari `?verifikasi_ulang=1`, KEPUTUSAN-1832). */
  readonly verifikasiUlang?: boolean;
  /** Hanya untuk test. */
  readonly klien?: KlienPendaftaranRekanan;
}

const LABEL_LAYANAN: Readonly<Record<string, string>> = { clinic: "Klinik", lab: "Laboratorium", outlet: "Outlet" };

/** Keputusan ditolak karena data rekanan berubah sejak halaman dibuka (`3504`, TD-760); halaman lalu dimuat ulang. */
const DATA_BERUBAH = "Data rekanan baru saja diubah. Halaman sudah dimuat ulang; periksa data terbaru, lalu ulangi keputusan Anda.";

/** Dialog penolakan yang sedang terbuka: satu dokumen (nomor urut untuk judul) atau seluruh pendaftaran. */
type Tolak = { readonly jenis: "dokumen"; readonly id: string; readonly urut: number } | { readonly jenis: "pendaftaran" };

/**
 * Detail pendaftaran rekanan (US-205 AC1/AC2): data rekanan, layanan, dokumen izin (dibuka lewat URL bertanda tangan
 * berumur pendek, ADR-018; setiap pembukaan tercatat di audit), pemeriksaan setiap dokumen (setujui, atau tolak dengan
 * alasan), keputusan verifikasi (Aktif bila semua dokumen disetujui, atau Ditolak dengan alasan), tiga syarat tampil,
 * dan ringkasan rekening (4 digit terakhir saja). Pendaftaran Menunggu verifikasi atau Ditolak dapat dihapus dengan
 * alasan (soft delete, ADR-003), kecuali rekanan yang pernah Aktif lalu dikembalikan ke verifikasi (KEPUTUSAN-1832):
 * rekanan seperti ini ditandai "Verifikasi ulang". Tombol "Ubah data" tampil bila server menyatakan ada data yang dapat
 * diubah (Menunggu verifikasi atau Aktif, KEPUTUSAN-1823). Setiap keputusan membawa `data_version` detail yang tampil
 * (TD-760).
 */
export function DetailPendaftaranRekanan({
  csrfToken,
  partnerId,
  baru = false,
  diubah = false,
  periksaUlang = false,
  verifikasiUlang = false,
  klien,
}: DetailPendaftaranRekananProps) {
  const api = useMemo(() => klien ?? buatKlienPendaftaranRekanan(csrfToken), [klien, csrfToken]);
  const router = useRouter();
  const idAlasan = useId();
  const [d, setD] = useState<DetailPendaftaran | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [galatDok, setGalatDok] = useState<Gagal | null>(null);
  const [hapusBuka, setHapusBuka] = useState(false);
  const [alasan, setAlasan] = useState("");
  const [galatAlasan, setGalatAlasan] = useState<string | null>(null);
  const [galatHapus, setGalatHapus] = useState<Gagal | null>(null);
  const [sibuk, setSibuk] = useState(false);
  /** Aksi pemeriksaan yang sedang berjalan (ID dokumen atau "verifikasi"), untuk status tombol. */
  const [proses, setProses] = useState<string | null>(null);
  const [galatAksi, setGalatAksi] = useState<GalatTampil | null>(null);
  const [tolak, setTolak] = useState<Tolak | null>(null);
  const [galatTolak, setGalatTolak] = useState<{ readonly umum: GalatTampil | null; readonly isian: string | null }>({ umum: null, isian: null });
  const [verifikasiBuka, setVerifikasiBuka] = useState(false);
  const [galatVerifikasi, setGalatVerifikasi] = useState<GalatTampil | null>(null);

  const muat = useCallback(async () => {
    const h = await api.detail(partnerId);
    if (h.ok) setD(h.data);
    else setGalat(h);
  }, [api, partnerId]);
  useEffect(() => {
    void muat();
  }, [muat]);

  const bukaDokumen = async (id: string) => {
    setGalatDok(null);
    const h = await api.bukaDokumen(id);
    if (h.ok) window.open(h.data.url, "_blank", "noopener,noreferrer");
    else setGalatDok(h);
  };

  /**
   * Pesan galat untuk keputusan: data rekanan berubah sejak halaman dibuka (`3504`, TD-760) dijelaskan sebagai muat
   * ulang; selain itu pesan isian dari server bila ada (mis. dokumen kedaluwarsa), lalu pesan kode.
   */
  const pesanGagal = (h: Gagal): string =>
    h.kode === RC.dataRekananBerubah ? DATA_BERUBAH : (h.isian[0]?.message ?? h.pesan);
  /**
   * Galat server yang ditampilkan lewat `PesanGalat` (bo34): status dan kode ikut disimpan supaya 401 menampilkan
   * "Masuk lagi" dan 403/500/503 tidak. Pesan isian/kode lewat `pesanGagal`; 401 memakai teks sesi dari klien.
   */
  const tampilGagal = (h: Gagal, pesan: string = pesanGagal(h)): GalatTampil => ({
    status: h.status,
    kode: h.kode,
    pesan: perluMasukLagi(h) ? h.pesan : pesan,
  });

  const setujuiDokumen = async (id: string) => {
    if (proses !== null || d === null) return;
    setProses(id);
    setGalatAksi(null);
    const h = await api.periksaDokumen(id, "approve", null, d.data_version);
    setProses(null);
    if (!h.ok) setGalatAksi(tampilGagal(h));
    await muat();
  };

  const kirimTolak = async (alasan: string) => {
    if (tolak === null || proses !== null || d === null) return;
    setProses("tolak");
    setGalatTolak({ umum: null, isian: null });
    const h: Hasil<unknown> =
      tolak.jenis === "dokumen"
        ? await api.periksaDokumen(tolak.id, "reject", alasan, d.data_version)
        : await api.putuskan(partnerId, "reject", alasan, d.data_version);
    setProses(null);
    if (h.ok) {
      setTolak(null);
      setGalatAksi(null);
      await muat();
      return;
    }
    if (h.kode === RC.dataRekananBerubah) {
      // Detail dimuat ulang di belakang dialog; alasan yang sudah ditulis tetap di dialog untuk dikirim ulang.
      setGalatTolak({ umum: tampilGagal(h, DATA_BERUBAH), isian: null });
      await muat();
      return;
    }
    const isian = h.isian.find((e) => e.field === "rejection_reason" || e.field === "reason");
    setGalatTolak(isian === undefined ? { umum: tampilGagal(h, h.pesan), isian: null } : { umum: null, isian: isian.message });
  };

  const verifikasi = async () => {
    if (proses !== null || d === null) return;
    setProses("verifikasi");
    setGalatVerifikasi(null);
    const h = await api.putuskan(partnerId, "approve", null, d.data_version);
    setProses(null);
    if (h.ok) {
      setVerifikasiBuka(false);
      setGalatAksi(null);
      await muat();
      return;
    }
    setGalatVerifikasi(tampilGagal(h));
    if (h.kode === RC.dataRekananBerubah) await muat();
  };

  const hapus = async () => {
    if (sibuk) return;
    const a = alasan.trim();
    if (a === "") {
      setGalatAlasan("Tulis alasan penghapusan.");
      return;
    }
    setSibuk(true);
    setGalatHapus(null);
    const h = await api.hapus(partnerId, a);
    setSibuk(false);
    if (h.ok) {
      setHapusBuka(false);
      router.push("/pendaftaran-rekanan");
      return;
    }
    const isianAlasan = h.isian.find((e) => e.field === "delete_reason");
    if (isianAlasan !== undefined) setGalatAlasan(isianAlasan.message);
    else setGalatHapus(h);
  };

  const remah = (
    <Link href="/pendaftaran-rekanan" prefetch={false}>
      Pendaftaran rekanan
    </Link>
  );

  if (d === null) {
    return (
      <Halaman judul="Detail rekanan" remah={remah}>
        {galat === null ? (
          <Card loading aria-label="Memuat rekanan" />
        ) : (
          <Alert variant="danger" title="Rekanan gagal dimuat">
            <PesanGalat galat={galat} />
          </Alert>
        )}
      </Halaman>
    );
  }

  const p = d;
  const outlet = p.capabilities.includes("outlet") && p.partner_type === "clinic";
  const st = statusRekanan(p.lifecycle_status);
  const menunggu = p.lifecycle_status === "pending_verification";
  const pernahAktif = p.reverification_requested_at !== null && p.reverification_requested_at !== undefined;
  const bolehHapus = !pernahAktif && (menunggu || p.lifecycle_status === "rejected");
  const hariIni = hariIniWib();
  const terbuka = p.license_documents.filter((x) => x.review_status !== "superseded");
  const disetujui = terbuka.filter((x) => x.review_status === "approved").length;
  const adaDitolak = terbuka.some((x) => x.review_status === "rejected");
  const siapVerifikasi = terbuka.length > 0 && disetujui === terbuka.length;

  return (
    <Halaman
      judul={p.display_name}
      remah={remah}
      sub={
        <>
          <Badge tone={st.tone}>{st.label}</Badge>
          {menunggu && pernahAktif ? <Badge tone="info">Verifikasi ulang</Badge> : null}
          <span>{outlet ? `${labelJenis(p.partner_type)} + outlet` : labelJenis(p.partner_type)}</span>
        </>
      }
      bantu={`Didaftarkan ${formatWib(p.registered_at)}.`}
    >
      {baru ? (
        <Alert variant="success" title="Rekanan terdaftar">
          Status Menunggu verifikasi. Langkah berikutnya: periksa dokumen izin, atur margin, dan aktifkan integrasi. Rekening penerima dimasukkan Keuangan.
        </Alert>
      ) : null}
      {diubah && !baru && verifikasiUlang ? (
        <Alert variant="warning" title="Rekanan kembali ke Menunggu verifikasi">
          Nama badan usaha atau jenis rekanan berubah. Rekanan tidak menerima pesanan baru sampai diverifikasi ulang.
          {periksaUlang ? " Periksa ulang setiap dokumen izin terhadap data baru, lalu verifikasi rekanan." : " Dokumen izin tetap disetujui; verifikasi ulang rekanan bila data sudah benar."}{" "}
          Perubahan tercatat di audit log.
        </Alert>
      ) : null}
      {diubah && !baru && !verifikasiUlang && !periksaUlang ? (
        <Alert variant="success" title="Data rekanan diperbarui">
          Perubahan tersimpan dan tercatat di audit log. Dokumen izin dan rekening tidak berubah.
        </Alert>
      ) : null}
      {diubah && !baru && !verifikasiUlang && periksaUlang ? (
        <Alert variant="warning" title="Data rekanan diperbarui, dokumen perlu diperiksa ulang">
          Nama badan usaha atau jenis rekanan berubah, sehingga dokumen izin yang sudah disetujui kembali ke Menunggu pemeriksaan. Cocokkan
          setiap dokumen dengan data baru sebelum memverifikasi rekanan. Perubahan tercatat di audit log.
        </Alert>
      ) : null}
      {p.lifecycle_status === "rejected" ? (
        <Alert variant="danger" title="Pendaftaran ditolak">
          {p.status_reason === null || p.status_reason === undefined ? "Tanpa alasan tercatat." : `Alasan: ${p.status_reason}`}
        </Alert>
      ) : null}
      {menunggu && pernahAktif && !(diubah && verifikasiUlang) ? (
        <Alert variant="info" title="Verifikasi ulang rekanan yang pernah Aktif">
          {`Dikembalikan ke verifikasi ${formatWib(p.reverification_requested_at ?? "")} karena nama badan usaha atau jenis rekanan berubah. Selama itu rekanan tidak menerima pesanan baru; pesanan dan jadwal yang sudah ada tetap berjalan.`}
        </Alert>
      ) : null}
      {p.lifecycle_status === "active" ? (
        <Alert variant="success" title="Rekanan terverifikasi">
          Dokumen izin sudah disetujui. Rekanan tampil untuk pasien setelah margin dan integrasi juga terpenuhi.
        </Alert>
      ) : null}

      <section className="bo-bagian" aria-labelledby="det-syarat">
        <h2 id="det-syarat">Syarat tampil untuk pasien</h2>
        <p className="bo-bantu">Rekanan baru tampil di aplikasi pasien setelah ketiga syarat terpenuhi.</p>
        <SyaratTampil
          gaya="lengkap"
          dokumen={p.conditions.documents_approved}
          margin={p.conditions.margin_configured}
          integrasi={p.conditions.integration_active}
        />
      </section>

      <section className="bo-bagian" aria-labelledby="det-data">
        {p.editable_fields.length > 0 ? (
          <div className="bo-judul-baris">
            <h2 id="det-data">Data rekanan</h2>
            <Link className="rs-btn rs-btn--secondary" href={`/pendaftaran-rekanan/${p.partner_id}/ubah`} prefetch={false}>
              <Icon name="edit" size={18} />
              Ubah data
            </Link>
          </div>
        ) : (
          <h2 id="det-data">Data rekanan</h2>
        )}
        <dl className="bo-dl">
          <dt>Nama badan usaha</dt>
          <dd>{p.legal_name}</dd>
          <dt>Nama tampil</dt>
          <dd>{p.display_name}</dd>
          <dt>Layanan</dt>
          <dd>{p.capabilities.map((c) => LABEL_LAYANAN[c] ?? c).join(", ")}</dd>
          <dt>Alamat</dt>
          <dd>
            {p.address_line}, {p.city_name}, {p.province_name}
            {p.postal_code === null || p.postal_code === undefined ? "" : ` ${p.postal_code}`}
          </dd>
          <dt>Zona waktu</dt>
          <dd>{labelZona(p.time_zone)}</dd>
          <dt>Sumber sistem</dt>
          <dd>{labelSumber(p.system_source)}</dd>
          <dt>Integrasi</dt>
          <dd>{labelIntegrasi(p.integration_status)}</dd>
        </dl>
      </section>

      <section className="bo-bagian" aria-labelledby="det-dokumen">
        <h2 id="det-dokumen">Dokumen izin usaha</h2>
        {menunggu ? (
          <p className="bo-bantu">Buka setiap dokumen, cocokkan dengan data rekanan, lalu setujui atau tolak dengan alasan.</p>
        ) : null}
        {galatDok === null ? null : (
          <Alert variant="danger" title="Dokumen gagal dibuka">
            <PesanGalat galat={galatDok} />
          </Alert>
        )}
        {galatAksi === null ? null : (
          <Alert variant="danger" title="Pemeriksaan tidak tersimpan">
            <PesanGalat galat={galatAksi} />
          </Alert>
        )}
        {p.license_documents.length === 0 ? (
          <p className="bo-bantu">Belum ada dokumen.</p>
        ) : (
          <ul className="bo-dokumen">
            {p.license_documents.map((doc, n) => {
              const sd = statusDokumen(doc.review_status);
              const urut = n + 1;
              const kedaluwarsa = dokumenKedaluwarsa(doc.expires_on, hariIni);
              const periksa = menunggu && doc.review_status === "pending";
              return (
                <li key={doc.license_document_id}>
                  <span>
                    <strong>Izin usaha {urut}</strong>
                    <span className="bo-sub">
                      {doc.document_number === null || doc.document_number === undefined ? "Tanpa nomor" : `No. ${doc.document_number}`}
                      {" · "}
                      {doc.expires_on === null || doc.expires_on === undefined
                        ? "Masa berlaku tidak diisi"
                        : kedaluwarsa
                          ? `Berakhir ${formatTanggal(doc.expires_on)} (sudah lewat)`
                          : `Berlaku sampai ${formatTanggal(doc.expires_on)}`}
                    </span>
                    {doc.review_status === "rejected" && doc.rejection_reason !== null && doc.rejection_reason !== undefined ? (
                      <span className="bo-sub bo-dokumen__alasan">Alasan penolakan: {doc.rejection_reason}</span>
                    ) : null}
                    {periksa && kedaluwarsa ? (
                      <span className="bo-sub bo-dokumen__alasan">Dokumen sudah lewat tanggal berakhir dan tidak dapat disetujui.</span>
                    ) : null}
                  </span>
                  <span className="bo-berkas">
                    <Badge tone={sd.tone}>{sd.label}</Badge>
                    <Button
                      variant="secondary"
                      type="button"
                      aria-label={`Buka dokumen izin usaha ${String(urut)}`}
                      onClick={() => void bukaDokumen(doc.license_document_id)}
                    >
                      <Icon name="description" size={18} />
                      Buka
                    </Button>
                    {periksa ? (
                      <>
                        <Button
                          variant="secondary"
                          type="button"
                          disabled={proses !== null}
                          aria-label={`Tolak dokumen izin usaha ${String(urut)}`}
                          onClick={() => {
                            setGalatTolak({ umum: null, isian: null });
                            setTolak({ jenis: "dokumen", id: doc.license_document_id, urut });
                          }}
                        >
                          <Icon name="close" size={18} />
                          Tolak
                        </Button>
                        {kedaluwarsa ? null : (
                          <Button
                            variant="primary"
                            type="button"
                            disabled={proses !== null && proses !== doc.license_document_id}
                            loading={proses === doc.license_document_id}
                            loadingLabel="Menyetujui..."
                            aria-label={`Setujui dokumen izin usaha ${String(urut)}`}
                            onClick={() => void setujuiDokumen(doc.license_document_id)}
                          >
                            <Icon name="check" size={18} />
                            Setujui
                          </Button>
                        )}
                      </>
                    ) : null}
                  </span>
                </li>
              );
            })}
          </ul>
        )}
      </section>

      {menunggu ? (
        <section className="bo-bagian bo-verif-rekanan" aria-labelledby="det-keputusan">
          <h2 id="det-keputusan">Keputusan verifikasi</h2>
          <p>
            <strong>
              {disetujui} dari {terbuka.length} dokumen disetujui.
            </strong>{" "}
            {siapVerifikasi
              ? "Rekanan siap diverifikasi."
              : adaDitolak
                ? "Ada dokumen yang ditolak, sehingga rekanan tidak dapat diverifikasi. Tolak pendaftaran ini, lalu daftarkan ulang dengan dokumen yang benar."
                : "Setujui semua dokumen izin untuk memverifikasi rekanan."}
          </p>
          <div className="bo-tombol-baris">
            <Button
              variant="secondary"
              type="button"
              disabled={proses !== null}
              onClick={() => {
                setGalatTolak({ umum: null, isian: null });
                setTolak({ jenis: "pendaftaran" });
              }}
            >
              <Icon name="close" size={18} />
              Tolak pendaftaran
            </Button>
            <Button
              variant="primary"
              type="button"
              disabled={!siapVerifikasi || proses !== null}
              onClick={() => {
                setGalatVerifikasi(null);
                setVerifikasiBuka(true);
              }}
            >
              <Icon name="shield" size={18} />
              Verifikasi rekanan
            </Button>
          </div>
        </section>
      ) : null}

      <section className="bo-bagian" aria-labelledby="det-rekening">
        <h2 id="det-rekening">Rekening penerima</h2>
        <p>
          {p.settlement.active_account_last4 === null || p.settlement.active_account_last4 === undefined
            ? p.settlement.has_pending_account
              ? "Rekening sudah dimasukkan Keuangan dan menunggu persetujuan Verifikator."
              : "Belum ada rekening. Keuangan memasukkan rekening di menu Keuangan rekanan."
            : `Rekening aktif •••• ${p.settlement.active_account_last4}`}
        </p>
        <div>
          <Link className="rs-btn rs-btn--secondary" href={`/rekanan-keuangan/${p.partner_id}`} prefetch={false}>
            Buka keuangan rekanan
          </Link>
        </div>
      </section>

      {bolehHapus ? (
        <section className="bo-bagian" aria-labelledby="det-hapus">
          <h2 id="det-hapus">Hapus pendaftaran</h2>
          <p className="bo-bantu">Hanya untuk pendaftaran yang salah, ganda, atau ditolak. Data disimpan dengan tanda terhapus beserta alasannya.</p>
          <div>
            <Button variant="destructive" type="button" onClick={() => { setHapusBuka(true); }}>
              <Icon name="delete" size={18} />
              Hapus pendaftaran
            </Button>
          </div>
        </section>
      ) : null}

      <DialogAlasan
        open={tolak !== null}
        judul={tolak?.jenis === "dokumen" ? `Tolak dokumen izin usaha ${String(tolak.urut)}?` : "Tolak pendaftaran rekanan?"}
        keterangan={
          tolak?.jenis === "dokumen"
            ? "Dokumen yang ditolak tidak dapat disetujui lagi. Rekanan hanya dapat diverifikasi bila semua dokumennya disetujui."
            : `${p.display_name} berstatus Ditolak dan tidak tampil untuk pasien. Keputusan ini tidak dapat dibatalkan.`
        }
        labelAlasan="Alasan penolakan"
        labelAksi={tolak?.jenis === "dokumen" ? "Tolak dokumen" : "Tolak pendaftaran"}
        labelSibuk="Menyimpan..."
        sibuk={proses === "tolak"}
        galat={galatTolak.umum}
        galatIsian={galatTolak.isian}
        onBatal={() => {
          if (proses !== "tolak") setTolak(null);
        }}
        onKirim={(a) => void kirimTolak(a)}
      />

      <Dialog
        open={verifikasiBuka}
        role="alertdialog"
        title="Verifikasi rekanan?"
        description={`${p.display_name} berstatus Aktif. Rekanan tampil untuk pasien setelah margin dan integrasi juga terpenuhi.`}
        dismissible={proses !== "verifikasi"}
        onClose={() => {
          setVerifikasiBuka(false);
        }}
        actions={
          <>
            <Button
              variant="secondary"
              type="button"
              disabled={proses === "verifikasi"}
              onClick={() => {
                setVerifikasiBuka(false);
              }}
            >
              Batal
            </Button>
            <Button variant="primary" type="button" loading={proses === "verifikasi"} loadingLabel="Memverifikasi..." onClick={() => void verifikasi()}>
              Verifikasi rekanan
            </Button>
          </>
        }
      >
        {galatVerifikasi === null ? null : (
          <Alert variant="danger" title="Rekanan belum dapat diverifikasi">
            <PesanGalat galat={galatVerifikasi} />
          </Alert>
        )}
      </Dialog>

      <Dialog
        open={hapusBuka}
        role="alertdialog"
        title="Hapus pendaftaran rekanan?"
        description={`${p.display_name} tidak lagi tampil di daftar rekanan.`}
        dismissible={!sibuk}
        onClose={() => { setHapusBuka(false); }}
        actions={
          <>
            <Button variant="secondary" type="button" disabled={sibuk} onClick={() => { setHapusBuka(false); }}>
              Batal
            </Button>
            <Button variant="destructive" type="button" loading={sibuk} loadingLabel="Menghapus..." onClick={() => void hapus()}>
              Hapus pendaftaran
            </Button>
          </>
        }
      >
        {galatHapus === null ? null : (
          <Alert variant="danger" title="Pendaftaran tidak dapat dihapus">
            <PesanGalat galat={galatHapus} />
          </Alert>
        )}
        <div className="rs-field">
          <label className="rs-field__label" htmlFor={idAlasan}>
            Alasan penghapusan
          </label>
          <textarea
            id={idAlasan}
            className="rs-field__input bo-textarea"
            maxLength={BATAS.delete_reason}
            rows={3}
            value={alasan}
            aria-invalid={galatAlasan === null ? undefined : true}
            aria-describedby={galatAlasan === null ? undefined : `${idAlasan}-galat`}
            onChange={(e) => {
              setAlasan(e.target.value);
              setGalatAlasan(null);
            }}
          />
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
    </Halaman>
  );
}
