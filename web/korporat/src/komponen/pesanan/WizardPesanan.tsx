"use client";

import {
  Alert,
  Badge,
  Button,
  Checkbox,
  DataTable,
  EmptyState,
  Icon,
  PageHeader,
  RadioCard,
  RadioCardGroup,
  Skeleton,
  Stepper,
  TextField,
} from "@rs/ui";
import Link from "next/link";
import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { GalatAkses, adalahGalatAkses } from "../hr/GalatAkses.tsx";
import { SeniLayanan } from "../Ilustrasi.tsx";
import { FilterLayanan } from "../katalog/FilterLayanan.tsx";
import { KartuPaket } from "../katalog/KartuPaket.tsx";
import { useSemuaGrup } from "../peserta/useSemuaGrup.ts";
import { buatKlienGrup, type Grup, type KlienGrup } from "../../lib/grup/klien.ts";
import { RUTE_DAFTAR_GRUP } from "../../lib/grup/model.ts";
import { gambarButir, useGambarKatalog } from "../../lib/katalog/gambar.ts";
import { buatKlienKatalog, type ButirKatalog, type Gagal, type KlienKatalog } from "../../lib/katalog/klien.ts";
import { SARINGAN_KOSONG, formatRupiah, kelompokkan, saring, teksKapasitas, type SaringanLayanan } from "../../lib/katalog/model.ts";
import {
  KODE_PESERTA_BERUBAH,
  KODE_RINGKASAN_BERUBAH,
  KODE_RINGKASAN_SUDAH_DIPAKAI,
  UKURAN_HALAMAN_PESERTA,
  buatKlienPesanan,
  type GagalPesanan,
  type IsianPesanan,
  type KlienPesanan,
  type LokasiPesanan,
  type PesertaPratinjau,
  type PratinjauPeserta,
  type RingkasanHarga,
} from "../../lib/pesanan/klien.ts";
import {
  LABEL_STATUS_JUMLAH,
  LANGKAH_WIZARD,
  PANJANG_ALAMAT_MAKS,
  TEKS_SYARAT_PEMESANAN,
  labelPpnPihak,
  labelLokasi,
  rutePesanan,
  rutePesananDibuat,
  teksJumlahPeserta,
} from "../../lib/pesanan/model.ts";

export interface WizardPesananProps {
  readonly csrfToken: string;
  /** `catalog_item_id` dari `?paket=` (tidak dipercaya): paket katalog yang ada membuka langkah 2. Kosong = langkah 1. */
  readonly paketId: string;
  /**
   * ID pesanan Dibatalkan dari `?pengganti=` (tidak dipercaya; US-1920 AC2, KEPUTUSAN-1435): paket, lokasi, alamat, dan
   * pilihan peserta pesanan itu diisikan sebagai awal dan dapat diubah. Kosong = wizard biasa.
   */
  readonly penggantiId?: string;
  /** Hanya untuk test. */
  readonly klienKatalog?: KlienKatalog;
  readonly klienPesanan?: KlienPesanan;
  readonly klienGrup?: KlienGrup;
  readonly arahkan?: (url: string) => void;
}

/** Galat kotak centang syarat bila konfirmasi ditekan tanpa centang (DG §5.3: menyebut cara memperbaiki). */
export const PESAN_WAJIB_SETUJU = "Centang persetujuan syarat pemesanan untuk melanjutkan konfirmasi.";
export const PESAN_PILIH_PAKET = "Pilih satu layanan untuk melanjutkan.";
export const PESAN_ALAMAT = "Isi alamat pelaksanaan di kantor perusahaan.";
export const PESAN_PILIH_PESERTA = "Pilih Semua peserta atau minimal satu grup.";
export const PESAN_DI_ATAS_MAKSIMUM =
  "Jumlah peserta melebihi maksimum layanan. Kurangi grup yang dipilih, atau hubungi kami untuk pesanan yang lebih besar.";

/** Isian awal dari pesanan Dibatalkan (US-1920 AC2). */
interface IsianPengganti {
  /** Nama paket pesanan asal (untuk teks pemberitahuan). */
  readonly namaPaket: string;
  /** Paket asal tidak ada lagi di katalog perusahaan: HR memilih paket lain. */
  readonly paketHilang: boolean;
  /** Sebagian grup pesanan asal sudah dihapus sehingga tidak dipilih. */
  readonly grupHilang: boolean;
}

export const PESAN_PENGGANTI_GAGAL =
  "Isian pesanan yang dibatalkan tidak dapat dimuat. Anda tetap dapat membuat pesanan dari awal.";

/** Pilihan peserta di langkah 3: bawaan "Semua peserta" (U-13, KEPUTUSAN-1438), atau gabungan grup. */
type Pilihan = { readonly semua: true } | { readonly semua: false; readonly grup: readonly string[] };
const SEMUA: Pilihan = { semua: true };

const isianPilihan = (p: Pilihan) =>
  p.semua ? { all_participants: true } : { participant_group_ids: [...p.grup] };

const arahkanBawaan = (url: string) => {
  window.location.assign(url);
};

/** Pratinjau yang sedang tampil, beserta pilihan dan paket yang menghasilkannya (respons basi diabaikan). */
interface KeadaanPratinjau {
  readonly kunci: string;
  readonly data: PratinjauPeserta | null;
  readonly butir: readonly PesertaPratinjau[];
  readonly galat: GagalPesanan | null;
  readonly memuat: boolean;
}

const kunciPratinjau = (paket: string, p: Pilihan): string => `${paket}|${p.semua ? "*" : [...p.grup].sort().join(",")}`;

/**
 * Wizard pesanan korporat empat langkah (CR-051 U-8/U-8a, KEPUTUSAN-1417; US-1906 AC1-AC4; brief KR-22/KR-23 digabung):
 * 1 Paket (kartu gaya OTA, seni per jenis layanan sebagai pengganti gambar, KEPUTUSAN-1471), 2 Lokasi, 3 Peserta (Semua
 * peserta atau grup, pratinjau gabungan dari server dengan penanda minimal/maksimal), 4 Ringkasan dan konfirmasi.
 * Penanda langkah, Kembali/Lanjut di setiap langkah, isian tetap saat kembali; panel ringkasan pilihan di samping
 * (mockup wizard yang disetujui user, CR-051 U-12). Jumlah peserta tidak pernah diketik: dihitung server dari
 * pilihan (AC1d) dan dikunci lewat `participant_set_version`. Daftar peserta berubah sejak pratinjau (`3131`): pratinjau
 * terbaru dimuat dan HR meninjau ulang (AC4, KEPUTUSAN-1423); harga berubah (`3123`): ringkasan terbaru wajib disetujui
 * ulang. Tombol utama tidak dinonaktifkan untuk validasi (KEPUTUSAN-168, KEPUTUSAN-1440); konfirmasi terkunci
 * "Memproses..." selama permintaan (KU-05). Teks syarat masih dummy (TD-381).
 */
export function WizardPesanan({
  csrfToken,
  paketId,
  penggantiId = "",
  klienKatalog,
  klienPesanan,
  klienGrup,
  arahkan,
}: WizardPesananProps) {
  const katalog = useMemo(() => klienKatalog ?? buatKlienKatalog(csrfToken), [klienKatalog, csrfToken]);
  const api = useMemo(() => klienPesanan ?? buatKlienPesanan(csrfToken), [klienPesanan, csrfToken]);
  const apiGrup = useMemo(() => klienGrup ?? buatKlienGrup(csrfToken), [klienGrup, csrfToken]);
  const pindah = arahkan ?? arahkanBawaan;
  const semuaGrup = useSemuaGrup(apiGrup);

  const [daftarPaket, setDaftarPaket] = useState<readonly ButirKatalog[] | null>(null);
  const petaGambar = useGambarKatalog(katalog, daftarPaket);
  const [galatMuat, setGalatMuat] = useState<Gagal | null>(null);
  const [paketTautanHilang, setPaketTautanHilang] = useState(false);
  const [langkah, setLangkah] = useState(0);
  const [paket, setPaket] = useState<ButirKatalog | null>(null);
  const [lokasi, setLokasi] = useState<LokasiPesanan>("partner_site");
  const [alamat, setAlamat] = useState("");
  const [pilihan, setPilihan] = useState<Pilihan>(SEMUA);
  const [pratinjau, setPratinjau] = useState<KeadaanPratinjau | null>(null);
  const [isianGalat, setIsianGalat] = useState<Readonly<Record<string, string>>>({});
  const [galat, setGalat] = useState<GagalPesanan | null>(null);
  const [pesertaBerubah, setPesertaBerubah] = useState(false);
  const [ringkasan, setRingkasan] = useState<RingkasanHarga | null>(null);
  const [isianTerkirim, setIsianTerkirim] = useState<IsianPesanan | null>(null);
  const [hargaBerubah, setHargaBerubah] = useState(false);
  const [memuat, setMemuat] = useState(false);
  const [setuju, setSetuju] = useState(false);
  const [galatSetuju, setGalatSetuju] = useState<string | null>(null);
  const judulLangkah = useRef<HTMLHeadingElement>(null);
  const kotakSetuju = useRef<HTMLDivElement>(null);
  const fokusSiap = useRef(false);
  const kunciAktif = useRef("");
  const [pengganti, setPengganti] = useState<IsianPengganti | null>(null);
  const [penggantiGagal, setPenggantiGagal] = useState(false);
  /** Grup dari pesanan asal yang belum dicocokkan dengan daftar grup terkini (grup terhapus dibuang). */
  const grupAsal = useRef<readonly string[] | null>(null);

  useEffect(() => {
    void (async () => {
      const h = await katalog.daftar();
      if (!h.ok) {
        setGalatMuat(h);
        return;
      }
      setDaftarPaket(h.data);
      if (penggantiId !== "") {
        const asal = await api.detail(penggantiId);
        if (!asal.ok || asal.data.status !== "cancelled") {
          setPenggantiGagal(true);
          return;
        }
        const o = asal.data;
        const b = h.data.find((x) => x.catalog_item_id === o.catalog_item_id) ?? null;
        setPaket(b);
        const onsite = o.location_kind === "onsite" && (b === null || b.onsite_available);
        setLokasi(onsite ? "onsite" : "partner_site");
        setAlamat(onsite ? (o.onsite_address ?? "") : "");
        const sel = o.participant_selection;
        if (sel?.kind === "groups") {
          const ids = sel.groups.map((g) => g.corporate_participant_group_id);
          grupAsal.current = ids;
          setPilihan({ semua: false, grup: ids });
        } else {
          setPilihan(SEMUA);
        }
        setPengganti({ namaPaket: o.service_name, paketHilang: b === null, grupHilang: false });
        return;
      }
      if (paketId === "") return;
      const dariTautan = h.data.find((b) => b.catalog_item_id === paketId);
      if (dariTautan === undefined) {
        setPaketTautanHilang(true);
        return;
      }
      setPaket(dariTautan);
      setLangkah(1);
    })();
  }, [katalog, api, paketId, penggantiId]);

  useEffect(() => {
    // Grup pesanan asal yang sudah dihapus tidak dipilih (pratinjau akan menolaknya); HR diberi tahu di langkah peserta.
    const asal = grupAsal.current;
    const daftar = semuaGrup.grup;
    if (asal === null || daftar === null) return;
    grupAsal.current = null;
    const ada = new Set(daftar.map((g) => g.corporate_participant_group_id));
    const tersisa = asal.filter((id) => ada.has(id));
    if (tersisa.length === asal.length) return;
    setPilihan({ semua: false, grup: tersisa });
    setPengganti((p) => (p === null ? p : { ...p, grupHilang: true }));
  }, [semuaGrup.grup]);

  useEffect(() => {
    // Fokus ke judul langkah setiap pindah langkah (bukan saat halaman pertama kali tampil).
    if (fokusSiap.current) judulLangkah.current?.focus();
  }, [langkah]);

  const muatPratinjau = useCallback(
    async (p: ButirKatalog, pil: Pilihan, lanjutan?: { readonly cursor: string; readonly sebelumnya: KeadaanPratinjau }) => {
      const kunci = kunciPratinjau(p.catalog_item_id, pil);
      kunciAktif.current = kunci;
      if (lanjutan === undefined) {
        setPratinjau({ kunci, data: null, butir: [], galat: null, memuat: true });
      } else {
        setPratinjau({ ...lanjutan.sebelumnya, memuat: true });
      }
      const h = await api.pratinjau({
        catalog_item_id: p.catalog_item_id,
        ...isianPilihan(pil),
        limit: UKURAN_HALAMAN_PESERTA,
        ...(lanjutan === undefined ? {} : { cursor: lanjutan.cursor }),
      });
      if (kunciAktif.current !== kunci) return null;
      if (!h.ok) {
        setPratinjau({ kunci, data: null, butir: [], galat: h, memuat: false });
        return null;
      }
      if (lanjutan !== undefined && lanjutan.sebelumnya.data?.participant_set_version !== h.data.participant_set_version) {
        // Daftar berubah di antara halaman: mulai ulang dari halaman pertama supaya tidak bercampur.
        setPesertaBerubah(true);
        return muatPratinjau(p, pil);
      }
      const butir = lanjutan === undefined ? h.data.items : [...lanjutan.sebelumnya.butir, ...h.data.items];
      setPratinjau({ kunci, data: h.data, butir, galat: null, memuat: false });
      return h.data;
    },
    [api],
  );

  useEffect(() => {
    if (langkah !== 2 || paket === null) return;
    const kunci = kunciPratinjau(paket.catalog_item_id, pilihan);
    if (pratinjau?.kunci === kunci && pratinjau.galat === null) return;
    if (!pilihan.semua && pilihan.grup.length === 0) {
      kunciAktif.current = kunci;
      setPratinjau(null);
      return;
    }
    void muatPratinjau(paket, pilihan);
    // Pratinjau dimuat ulang hanya bila paket, pilihan, atau langkah berubah.
  }, [langkah, paket, pilihan, muatPratinjau]);

  if (adalahGalatAkses(galatMuat)) {
    return <GalatAkses galat={galatMuat} {...(arahkan === undefined ? {} : { arahkan })} />;
  }

  const keLangkah = (n: number) => {
    fokusSiap.current = true;
    setIsianGalat({});
    setGalat(null);
    setLangkah(n);
  };

  const batalkanRingkasan = () => {
    setRingkasan(null);
    setIsianTerkirim(null);
    setHargaBerubah(false);
    setSetuju(false);
    setGalatSetuju(null);
  };

  const pilihPaket = (b: ButirKatalog) => {
    if (paket?.catalog_item_id !== b.catalog_item_id) {
      setPaket(b);
      batalkanRingkasan();
      if (!b.onsite_available) setLokasi("partner_site");
    }
    setPaketTautanHilang(false);
    keLangkah(1);
  };

  const ubahPilihan = (p: Pilihan) => {
    setPilihan(p);
    setPesertaBerubah(false);
    batalkanRingkasan();
    setIsianGalat({});
  };

  const alihkanGrup = (id: string, centang: boolean) => {
    const sekarang = pilihan.semua ? [] : pilihan.grup;
    const baru = centang ? [...sekarang.filter((g) => g !== id), id] : sekarang.filter((g) => g !== id);
    ubahPilihan({ semua: false, grup: baru });
  };

  const isian = (p: ButirKatalog, data: PratinjauPeserta): IsianPesanan => ({
    catalog_item_id: p.catalog_item_id,
    location_kind: lokasi,
    onsite_address: lokasi === "onsite" ? alamat : null,
    ...isianPilihan(pilihan),
    participant_set_version: data.participant_set_version,
  });

  /** Galat ringkasan/konfirmasi: daftar peserta berubah = kembali ke langkah 3 dengan pratinjau terbaru. */
  const tanganiGalat = async (h: GagalPesanan) => {
    if (paket !== null && (h.kode === KODE_PESERTA_BERUBAH || (h.status === 404 && !pilihan.semua))) {
      batalkanRingkasan();
      if (h.status === 404) semuaGrup.muatUlang();
      setPesertaBerubah(h.kode === KODE_PESERTA_BERUBAH);
      keLangkah(2);
      if (h.status === 404) setGalat(h);
      await muatPratinjau(paket, pilihan);
      return;
    }
    setGalat(h);
    setIsianGalat(h.isian);
  };

  const lanjut = async () => {
    if (memuat) return;
    if (langkah === 0) {
      if (paket === null) {
        setIsianGalat({ paket: PESAN_PILIH_PAKET });
        return;
      }
      keLangkah(1);
      return;
    }
    if (langkah === 1) {
      if (lokasi === "onsite" && alamat.trim() === "") {
        setIsianGalat({ onsite_address: PESAN_ALAMAT });
        return;
      }
      keLangkah(2);
      return;
    }
    if (langkah === 2 && paket !== null) {
      const data = pratinjau?.data ?? null;
      if (!pilihan.semua && pilihan.grup.length === 0) {
        setIsianGalat({ participant_group_ids: PESAN_PILIH_PESERTA });
        return;
      }
      if (pratinjau?.memuat === true) return;
      if (data === null) {
        // Pratinjau gagal (misalnya `3122` pengaturan pajak belum lengkap): Lanjut tidak boleh diam. Galat ditampilkan
        // di atas langkah dan fokus ke judul (browser menggulir ke sana), supaya terlihat meski peringatan di bawah daftar grup tidak.
        if (pratinjau?.galat) {
          setGalat(pratinjau.galat);
          judulLangkah.current?.focus();
        }
        return;
      }
      if (data.count_status === "above_maximum") {
        setIsianGalat({ participant_group_ids: PESAN_DI_ATAS_MAKSIMUM });
        return;
      }
      setMemuat(true);
      const kirim = isian(paket, data);
      const h = await api.ringkas(kirim);
      setMemuat(false);
      if (!h.ok) {
        await tanganiGalat(h);
        return;
      }
      setPesertaBerubah(false);
      setIsianTerkirim(kirim);
      setRingkasan(h.data);
      keLangkah(3);
    }
  };

  const konfirmasi = async () => {
    if (memuat || ringkasan === null || isianTerkirim === null) return;
    if (!setuju) {
      setGalatSetuju(PESAN_WAJIB_SETUJU);
      kotakSetuju.current?.querySelector("input")?.focus();
      return;
    }
    setMemuat(true);
    const h = await api.konfirmasi(ringkasan, isianTerkirim);
    if (h.ok) {
      const id = h.data.pesanan.corporate_order_id;
      pindah(h.data.baru ? rutePesananDibuat(id) : rutePesanan(id));
      return;
    }
    if (h.kode === KODE_RINGKASAN_BERUBAH || h.kode === KODE_RINGKASAN_SUDAH_DIPAKAI) {
      const baru = await api.ringkas(isianTerkirim);
      if (baru.ok) {
        setRingkasan(baru.data);
        setHargaBerubah(true);
        setSetuju(false);
        setGalat(null);
      } else {
        await tanganiGalat(baru);
      }
    } else {
      await tanganiGalat(h);
    }
    setMemuat(false);
  };

  const data = pratinjau?.data ?? null;
  const jumlahTerpilih = data?.participant_count;
  const tombolLanjut =
    langkah === 0 ? "Lanjut ke lokasi" : langkah === 1 ? "Lanjut ke peserta" : langkah === 2 ? "Lanjut ke ringkasan" : null;
  const DESKRIPSI = [
    "Pilih layanan untuk karyawan Anda. Saring menurut provider atau jenis layanan.",
    "Pilih tempat pemeriksaan dilaksanakan.",
    "Pilih semua peserta atau kelompok karyawan yang akan ikut. Peserta yang ada di lebih dari satu grup dihitung sekali.",
    "Periksa pesanan dan rincian harga, lalu konfirmasi.",
  ] as const;

  return (
    <section aria-labelledby="judul-buat-pesanan" className="kp-halaman kp-wizard">
      <PageHeader
        title={pengganti === null ? "Buat pesanan" : "Buat pesanan pengganti"}
        titleId="judul-buat-pesanan"
        description={DESKRIPSI[langkah]}
        actions={
          <Link className="rs-btn rs-btn--text" href="/pesanan" prefetch={false}>
            Batalkan
          </Link>
        }
      />
      <div className="kp-panel kp-wizard__langkah">
        <Stepper steps={LANGKAH_WIZARD} current={langkah} label="Langkah pembuatan pesanan" />
      </div>
      <div className={langkah === 0 ? "kp-wizard__isi kp-wizard__isi--penuh" : "kp-wizard__isi"}>
        <div className="kp-panel kp-wizard__utama">
          <h2 ref={judulLangkah} tabIndex={-1} className="kp-wizard__judul">
            {["Pilih layanan", "Lokasi pelaksanaan", "Peserta", "Ringkasan dan konfirmasi"][langkah]}
          </h2>
          {galat === null ? null : (
            <Alert variant="danger" title={langkah === 3 ? "Pesanan belum dibuat" : "Belum dapat melanjutkan"}>
              {galat.pesan}
            </Alert>
          )}
          {penggantiGagal && langkah === 0 ? (
            <Alert variant="warning" title="Isian pesanan lama tidak dimuat">
              {PESAN_PENGGANTI_GAGAL}
            </Alert>
          ) : null}
          {pengganti !== null && langkah === 0 ? (
            <Alert variant="info" title="Isian dari pesanan yang dibatalkan">
              {pengganti.paketHilang
                ? `Layanan ${pengganti.namaPaket} tidak tersedia lagi untuk perusahaan Anda; pilih layanan lain. Lokasi dan pilihan peserta sudah diisikan.`
                : `Layanan, lokasi, dan pilihan peserta diambil dari pesanan ${pengganti.namaPaket} yang dibatalkan.`}{" "}
              Periksa dan ubah bila perlu; harga dan daftar peserta dihitung ulang.
            </Alert>
          ) : null}
          {pengganti?.grupHilang === true && langkah === 2 ? (
            <Alert variant="warning" title="Sebagian grup sudah dihapus">
              Grup dari pesanan lama yang sudah dihapus tidak dipilih. Periksa pilihan peserta di bawah.
            </Alert>
          ) : null}
          {langkah === 0 ? (
            <LangkahPaket
              daftar={daftarPaket}
              galatMuat={galatMuat}
              terpilih={paket}
              tautanHilang={paketTautanHilang}
              galat={isianGalat["paket"]}
              pilih={pilihPaket}
              gambar={petaGambar}
            />
          ) : null}
          {langkah === 1 && paket !== null ? (
            <LangkahLokasi
              paket={paket}
              lokasi={lokasi}
              alamat={alamat}
              galat={isianGalat}
              ubahLokasi={(l) => {
                setLokasi(l);
                batalkanRingkasan();
              }}
              ubahAlamat={(a) => {
                setAlamat(a);
                batalkanRingkasan();
              }}
            />
          ) : null}
          {langkah === 2 && paket !== null ? (
            <LangkahPeserta
              paket={paket}
              pilihan={pilihan}
              grup={semuaGrup.grup}
              grupGagal={semuaGrup.gagal}
              grupTerpotong={semuaGrup.terpotong}
              muatUlangGrup={semuaGrup.muatUlang}
              pratinjau={pratinjau}
              berubah={pesertaBerubah}
              galat={isianGalat["participant_group_ids"]}
              pilihSemua={() => {
                ubahPilihan(SEMUA);
              }}
              alihkanGrup={alihkanGrup}
              muatLagi={(cursor) => {
                if (pratinjau !== null) void muatPratinjau(paket, pilihan, { cursor, sebelumnya: pratinjau });
              }}
              cobaLagi={() => {
                void muatPratinjau(paket, pilihan);
              }}
            />
          ) : null}
          {langkah === 3 && ringkasan !== null ? (
            <LangkahRingkasan
              r={ringkasan}
              pilihan={pilihan}
              grup={semuaGrup.grup}
              hargaBerubah={hargaBerubah}
              setuju={setuju}
              galatSetuju={galatSetuju}
              kotakSetuju={kotakSetuju}
              ubahSetuju={(v) => {
                setSetuju(v);
                if (v) setGalatSetuju(null);
              }}
            />
          ) : null}
          <div className="kp-wizard__kaki">
            {langkah > 0 ? (
              <Button
                variant="secondary"
                onClick={() => {
                  keLangkah(langkah - 1);
                }}
                disabled={memuat}
              >
                <Icon name="chevron_left" />
                Kembali
              </Button>
            ) : (
              <span />
            )}
            <span className="kp-wizard__posisi">{`Langkah ${String(langkah + 1)} dari ${String(LANGKAH_WIZARD.length)}`}</span>
            {tombolLanjut === null ? (
              <Button onClick={() => void konfirmasi()} loading={memuat}>
                Konfirmasi pesanan dan terbitkan invoice
              </Button>
            ) : (
              <Button onClick={() => void lanjut()} loading={memuat}>
                {tombolLanjut}
                <Icon name="chevron_right" />
              </Button>
            )}
          </div>
        </div>
        {langkah === 0 ? null : (
          <PanelPilihan
            paket={paket}
            lokasi={lokasi}
            alamat={alamat}
            jumlah={langkah >= 2 ? (ringkasan?.participant_count ?? jumlahTerpilih ?? null) : null}
            statusJumlah={langkah >= 2 ? (data?.count_status ?? null) : null}
            ubah={keLangkah}
            terkunci={memuat}
          />
        )}
      </div>
    </section>
  );
}

function LangkahPaket({
  daftar,
  galatMuat,
  terpilih,
  tautanHilang,
  galat,
  pilih,
  gambar,
}: {
  readonly daftar: readonly ButirKatalog[] | null;
  readonly galatMuat: Gagal | null;
  readonly terpilih: ButirKatalog | null;
  readonly tautanHilang: boolean;
  readonly galat: string | undefined;
  readonly pilih: (b: ButirKatalog) => void;
  /** URL objek gambar paket per `image_url` (KEPUTUSAN-1471). */
  readonly gambar: ReadonlyMap<string, string>;
}) {
  const [saringan, setSaringan] = useState<SaringanLayanan>(SARINGAN_KOSONG);
  if (galatMuat !== null) return <Alert variant="danger" title="Layanan tidak dapat dimuat">{galatMuat.pesan}</Alert>;
  if (daftar === null) return <Skeleton lines={4} />;
  const hasil = saring(daftar, saringan);
  const kelompok = kelompokkan(hasil);
  return (
    <>
      {tautanHilang ? (
        <Alert variant="warning" title="Layanan dari tautan tidak tersedia">
          Layanan itu tidak tersedia untuk perusahaan Anda. Pilih layanan lain di bawah.
        </Alert>
      ) : null}
      {galat === undefined ? null : (
        <Alert variant="danger" title="Belum ada layanan yang dipilih">
          {galat}
        </Alert>
      )}
      {daftar.length === 0 ? (
        <EmptyState
          title="Belum ada layanan yang tersedia"
          headingLevel={3}
          icon="storefront"
          description="Layanan akan tampil di sini setelah layanan dan harganya siap."
        />
      ) : (
        <FilterLayanan semua={daftar} nilai={saringan} ubah={setSaringan} jumlahHasil={hasil.length} />
      )}
      {daftar.length > 0 && hasil.length === 0 ? (
        <EmptyState
          title="Tidak ada layanan yang cocok"
          headingLevel={3}
          icon="search"
          description="Coba ganti provider atau jenis layanan, atau tampilkan semua layanan."
          action={
            <Button
              variant="secondary"
              onClick={() => {
                setSaringan(SARINGAN_KOSONG);
              }}
            >
              Tampilkan semua layanan
            </Button>
          }
        />
      ) : null}
      <div className="kp-wizard__katalog">
        {kelompok.map((k) => (
          <section
            key={k.kunci}
            aria-labelledby={`wizard-jenis-${k.kunci}`}
            className="kp-kelompok kp-wizard__kelompok"
            data-jumlah={k.butir.length >= 3 ? "banyak" : String(k.butir.length)}
          >
            <h3 id={`wizard-jenis-${k.kunci}`}>{k.label}</h3>
            <ul className="kp-grid-paket">
              {k.butir.map((b) => {
                const dipilih = terpilih?.catalog_item_id === b.catalog_item_id;
                return (
                  <li key={b.catalog_item_id} data-dipilih={dipilih ? "ya" : undefined}>
                    {dipilih ? (
                      <span className="kp-kartu-paket__tanda" aria-hidden="true">
                        <Icon name="check" size={16} />
                        Dipilih
                      </span>
                    ) : null}
                    <KartuPaket
                      butir={b}
                      headingLevel={4}
                      imageUrl={gambarButir(gambar, b)}
                      pengganti={<SeniLayanan jenis={b.package_kind} />}
                      aksi={
                        <Button
                          variant={dipilih ? "secondary" : "primary"}
                          className="kp-kartu-paket__aksi"
                          aria-label={`${dipilih ? "Layanan terpilih" : "Pilih layanan"} ${b.service_name} di ${b.partner_name}`}
                          onClick={() => {
                            pilih(b);
                          }}
                        >
                          {dipilih ? "Dipilih, lanjutkan" : "Pilih layanan"}
                        </Button>
                      }
                    />
                  </li>
                );
              })}
            </ul>
          </section>
        ))}
      </div>
    </>
  );
}

function LangkahLokasi({
  paket,
  lokasi,
  alamat,
  galat,
  ubahLokasi,
  ubahAlamat,
}: {
  readonly paket: ButirKatalog;
  readonly lokasi: LokasiPesanan;
  readonly alamat: string;
  readonly galat: Readonly<Record<string, string>>;
  readonly ubahLokasi: (l: LokasiPesanan) => void;
  readonly ubahAlamat: (a: string) => void;
}) {
  return (
    <div className="kp-form kp-form-kolom">
      <RadioCardGroup legend="Lokasi pelaksanaan" {...(galat["location_kind"] === undefined ? {} : { error: galat["location_kind"] })}>
        <RadioCard
          name="lokasi"
          value="partner_site"
          title={`Di klinik/lab rekanan: ${paket.partner_name}`}
          description={`${paket.partner_city}, ${paket.partner_province}`}
          checked={lokasi === "partner_site"}
          onChange={() => {
            ubahLokasi("partner_site");
          }}
        />
        {paket.onsite_available ? (
          <RadioCard
            name="lokasi"
            value="onsite"
            title="Di kantor perusahaan (on-site)"
            description="Tim rekanan datang ke alamat kantor Anda."
            checked={lokasi === "onsite"}
            onChange={() => {
              ubahLokasi("onsite");
            }}
          />
        ) : null}
      </RadioCardGroup>
      {paket.onsite_available ? null : <p className="kp-catatan">Layanan ini hanya dapat dilaksanakan di lokasi rekanan.</p>}
      {lokasi === "onsite" ? (
        <TextField
          label="Alamat pelaksanaan"
          hint="Alamat kantor tempat pemeriksaan dilaksanakan."
          value={alamat}
          maxLength={PANJANG_ALAMAT_MAKS}
          autoComplete="street-address"
          onChange={(e) => {
            ubahAlamat(e.target.value);
          }}
          {...(galat["onsite_address"] === undefined ? {} : { error: galat["onsite_address"] })}
        />
      ) : null}
    </div>
  );
}

function LangkahPeserta({
  paket,
  pilihan,
  grup,
  grupGagal,
  grupTerpotong,
  muatUlangGrup,
  pratinjau,
  berubah,
  galat,
  pilihSemua,
  alihkanGrup,
  muatLagi,
  cobaLagi,
}: {
  readonly paket: ButirKatalog;
  readonly pilihan: Pilihan;
  readonly grup: readonly Grup[] | null;
  readonly grupGagal: Gagal | null;
  readonly grupTerpotong: boolean;
  readonly muatUlangGrup: () => void;
  readonly pratinjau: KeadaanPratinjau | null;
  readonly berubah: boolean;
  readonly galat: string | undefined;
  readonly pilihSemua: () => void;
  readonly alihkanGrup: (id: string, centang: boolean) => void;
  readonly muatLagi: (cursor: string) => void;
  readonly cobaLagi: () => void;
}) {
  const terpilih = (id: string) => !pilihan.semua && pilihan.grup.includes(id);
  const data = pratinjau?.data ?? null;
  return (
    <>
      {berubah ? (
        <Alert variant="warning" title="Daftar peserta berubah">
          Anggota grup atau data peserta berubah sejak Anda melihatnya. Daftar di bawah sudah diperbarui; tinjau lalu lanjutkan.
        </Alert>
      ) : null}
      <fieldset className="kp-wizard__pilihan" aria-describedby={galat === undefined ? undefined : "galat-pilihan-peserta"}>
        <legend className="kp-wizard__legend">Pilih peserta</legend>
        <label className="kp-pilihan-kartu" data-terpilih={pilihan.semua ? "ya" : undefined}>
          <input
            type="radio"
            className="rs-check__input"
            name="jenis-pilihan"
            checked={pilihan.semua}
            onChange={pilihSemua}
          />
          <span className="kp-pilihan-kartu__isi">
            <span className="kp-pilihan-kartu__nama">Semua peserta</span>
            <span className="kp-pilihan-kartu__ket">Semua peserta aktif perusahaan, tanpa duplikat.</span>
          </span>
        </label>
        <div className="kp-wizard__subjudul">
          <span>Atau pilih grup</span>
          <Link href={RUTE_DAFTAR_GRUP} prefetch={false}>
            Kelola grup
          </Link>
        </div>
        {grupGagal !== null ? (
          <Alert variant="danger" title="Grup tidak dapat dimuat">
            {grupGagal.pesan}{" "}
            <Button variant="text" onClick={muatUlangGrup}>
              Coba lagi
            </Button>
          </Alert>
        ) : grup === null ? (
          <Skeleton lines={2} />
        ) : grup.length === 0 ? (
          <p className="kp-catatan">Belum ada grup. Buat grup di menu Peserta untuk memesan per kelompok karyawan.</p>
        ) : (
          <ul className="kp-grid-pilihan">
            {grup.map((g) => {
              const kosong = g.member_count === 0;
              const on = terpilih(g.corporate_participant_group_id);
              return (
                <li key={g.corporate_participant_group_id}>
                  <label className="kp-pilihan-kartu" data-terpilih={on ? "ya" : undefined} data-kosong={kosong ? "ya" : undefined}>
                    <input
                      type="checkbox"
                      className="rs-check__input"
                      checked={on}
                      disabled={kosong}
                      onChange={(e) => {
                        alihkanGrup(g.corporate_participant_group_id, e.target.checked);
                      }}
                    />
                    <span className="kp-pilihan-kartu__isi">
                      <span className="kp-pilihan-kartu__nama">{g.name}</span>
                      <span className="kp-pilihan-kartu__ket">
                        {kosong ? "0 peserta, tidak dapat dipilih" : teksJumlahPeserta(g.member_count)}
                      </span>
                    </span>
                  </label>
                </li>
              );
            })}
          </ul>
        )}
        {grupTerpotong ? <p className="kp-kecil">Hanya 500 grup pertama (urut nama) yang ditampilkan.</p> : null}
        {galat === undefined ? null : (
          <p className="rs-field__error" id="galat-pilihan-peserta" role="alert">
            {galat}
          </p>
        )}
      </fieldset>
      {pratinjau !== null && pratinjau.galat !== null ? (
        <Alert variant="danger" title="Pratinjau peserta tidak dapat dimuat">
          {pratinjau.galat.pesan}{" "}
          <Button variant="text" onClick={cobaLagi}>
            Coba lagi
          </Button>
        </Alert>
      ) : null}
      {pratinjau === null ? null : data === null ? (
        pratinjau.galat === null ? <Skeleton lines={3} /> : null
      ) : (
        <>
          <JumlahTerpilih data={data} paket={paket} />
          <section aria-labelledby="judul-pratinjau" className="kp-wizard__pratinjau">
            <div className="kp-wizard__subjudul">
              <h3 id="judul-pratinjau">Pratinjau peserta</h3>
              <span className="kp-kecil">
                {data.groups.length === 0 ? "Semua peserta aktif" : `Dari ${String(data.groups.length)} grup`}
              </span>
            </div>
            <DataTable caption="Pratinjau peserta pesanan" className="kp-tabel-pratinjau rs-tabel-ringkas kp-tabel-ringkas">
              <thead>
                <tr>
                  <th scope="col">Nama</th>
                  <th scope="col" className="rs-kol-lebar">
                    Email
                  </th>
                  <th scope="col" className="rs-kol-lebar">
                    Nomor HP
                  </th>
                  <th scope="col" className="rs-kol-lebar">
                    Grup
                  </th>
                </tr>
              </thead>
              <tbody>
                {pratinjau.butir.map((p) => {
                  const email = p.email_masked ?? <span className="kp-tanpa-nilai">-</span>;
                  const hp = p.phone_masked ?? <span className="kp-tanpa-nilai">-</span>;
                  const grupP =
                    p.group_names.length === 0 ? (
                      <span className="kp-tanpa-nilai">-</span>
                    ) : (
                      <span className="kp-chip-grup-daftar">
                        {p.group_names.map((n) => (
                          <span key={n} className="kp-chip-grup">
                            {n}
                          </span>
                        ))}
                      </span>
                    );
                  return (
                    <tr key={p.corporate_participant_id}>
                      <th scope="row">
                        {p.full_name}
                        {/* Ponsel (TD-1140, KEPUTUSAN-2220): kolom sekunder berlabel di bawah nama; CSS menampilkan salah satunya. */}
                        <dl className="rs-ringkas-ponsel">
                          <div className="rs-ringkas-ponsel__penuh">
                            <dt>Email</dt>
                            <dd>{email}</dd>
                          </div>
                          <div className="rs-ringkas-ponsel__penuh">
                            <dt>Nomor HP</dt>
                            <dd>{hp}</dd>
                          </div>
                          <div className="rs-ringkas-ponsel__penuh">
                            <dt>Grup</dt>
                            <dd>{grupP}</dd>
                          </div>
                        </dl>
                      </th>
                      <td className="rs-kol-lebar">{email}</td>
                      <td className="rs-kol-lebar">{hp}</td>
                      <td className="rs-kol-lebar">{grupP}</td>
                    </tr>
                  );
                })}
              </tbody>
            </DataTable>
            <div className="kp-wizard__kaki-tabel">
              <span>
                Menampilkan {pratinjau.butir.length} dari <strong>{data.participant_count}</strong> peserta
              </span>
              {data.has_more && typeof data.next_cursor === "string" ? (
                <Button
                  variant="text"
                  loading={pratinjau.memuat}
                  onClick={() => {
                    if (typeof data.next_cursor === "string") muatLagi(data.next_cursor);
                  }}
                >
                  Tampilkan lebih banyak
                </Button>
              ) : null}
            </div>
          </section>
        </>
      )}
    </>
  );
}

function JumlahTerpilih({ data, paket }: { readonly data: PratinjauPeserta; readonly paket: ButirKatalog }) {
  const status = LABEL_STATUS_JUMLAH[data.count_status] ?? { label: "Status jumlah belum diketahui", tone: "neutral" as const };
  const skala = Math.max(data.max_participants, data.participant_count, 1);
  const persen = (n: number) => `${String(Math.min(100, Math.round((n / skala) * 100)))}%`;
  return (
    <div className="kp-jumlah-terpilih" aria-live="polite">
      <p className="kp-jumlah-terpilih__angka">
        <span className="kp-kecil">Peserta terpilih</span>
        <span>
          <strong>{data.participant_count}</strong> orang
        </span>
      </p>
      <div className="kp-jumlah-terpilih__batas">
        <span className="kp-kecil">Batas {paket.service_name}</span>
        <div className="kp-batang" aria-hidden="true">
          <span className="kp-batang__isi" style={{ width: persen(data.participant_count) }} />
          <span className="kp-batang__tanda" style={{ left: persen(data.min_participants) }} />
        </div>
        <span className="kp-kecil">
          min. {data.min_participants} · maks. {data.max_participants}
        </span>
      </div>
      <Badge tone={status.tone}>{status.label}</Badge>
      {data.count_status === "below_minimum" ? (
        <p className="kp-kecil kp-jumlah-terpilih__catatan">
          Tetap dapat dipesan; tagihan dihitung untuk {teksJumlahPeserta(data.min_participants)}.
        </p>
      ) : null}
    </div>
  );
}

function LangkahRingkasan({
  r,
  pilihan,
  grup,
  hargaBerubah,
  setuju,
  galatSetuju,
  kotakSetuju,
  ubahSetuju,
}: {
  readonly r: RingkasanHarga;
  readonly pilihan: Pilihan;
  readonly grup: readonly Grup[] | null;
  readonly hargaBerubah: boolean;
  readonly setuju: boolean;
  readonly galatSetuju: string | null;
  readonly kotakSetuju: React.RefObject<HTMLDivElement | null>;
  readonly ubahSetuju: (v: boolean) => void;
}) {
  const namaGrup = pilihan.semua
    ? []
    : pilihan.grup.map((id) => grup?.find((g) => g.corporate_participant_group_id === id)?.name ?? "Grup terpilih");
  return (
    <>
      {hargaBerubah ? (
        <Alert variant="warning" title="Harga atau ketersediaan layanan berubah">
          Ringkasan di bawah memakai nilai terbaru. Tinjau lalu konfirmasi ulang bila sudah sesuai.
        </Alert>
      ) : null}
      <dl className="kp-profil">
        <dt>Layanan</dt>
        <dd>{r.service_name}</dd>
        <dt>Rekanan</dt>
        <dd>{r.partner_name}</dd>
        <dt>Penerbit invoice layanan</dt>
        <dd>{r.issuer_name}</dd>
        <dt>Lokasi</dt>
        <dd>{labelLokasi(r.location_kind)}</dd>
        {r.location_kind === "onsite" && typeof r.onsite_address === "string" ? (
          <>
            <dt>Alamat pelaksanaan</dt>
            <dd>{r.onsite_address}</dd>
          </>
        ) : null}
        <dt>Peserta</dt>
        <dd>
          {teksJumlahPeserta(r.participant_count)}
          {pilihan.semua ? ", semua peserta aktif" : `, dari grup ${namaGrup.join(", ")}`}
        </dd>
      </dl>
      {r.billed_at_minimum ? (
        <Alert variant="info" title="Ditagih sebanyak peserta minimum">
          Jumlah peserta kurang dari minimum layanan ({teksJumlahPeserta(r.min_participants)}), sehingga tagihan dihitung untuk{" "}
          {teksJumlahPeserta(r.billed_participants)}.
        </Alert>
      ) : null}
      <DataTable framed={false} className="kp-rincian" caption="Rincian harga pesanan">
        <tbody>
          <tr>
            <th scope="row">Harga layanan klinik per peserta</th>
            <td className="rs-dt__num">{formatRupiah(r.partner_unit_price_idr)}</td>
          </tr>
          <tr>
            <th scope="row">Biaya platform Ruang Sehat per peserta</th>
            <td className="rs-dt__num">{formatRupiah(r.platform_fee_unit_idr)}</td>
          </tr>
          <tr>
            <th scope="row">Harga per peserta</th>
            <td className="rs-dt__num">{formatRupiah(r.unit_price_idr)}</td>
          </tr>
          <tr>
            <th scope="row">Jumlah ditagih</th>
            <td className="rs-dt__num">{teksJumlahPeserta(r.billed_participants)}</td>
          </tr>
          <tr>
            <th scope="row">Subtotal</th>
            <td className="rs-dt__num">{formatRupiah(r.subtotal_idr)}</td>
          </tr>
          <tr>
            <th scope="row">{labelPpnPihak("klinik", r.partner_tax.status, r.tax_rate_bp)}</th>
            <td className="rs-dt__num">{formatRupiah(r.partner_tax.tax_idr)}</td>
          </tr>
          <tr>
            <th scope="row">{labelPpnPihak("ruang_sehat", r.platform_tax.status, r.tax_rate_bp)}</th>
            <td className="rs-dt__num">{formatRupiah(r.platform_tax.tax_idr)}</td>
          </tr>
          <tr className="rs-dt__total">
            <th scope="row">Total</th>
            <td className="rs-dt__num">{formatRupiah(r.total_idr)}</td>
          </tr>
        </tbody>
      </DataTable>
      <p className="kp-catatan">
        Harga dikunci dan daftar peserta dibekukan saat Anda mengonfirmasi. Invoice terbit setelah konfirmasi.
      </p>
      <div ref={kotakSetuju}>
        <Checkbox
          label={TEKS_SYARAT_PEMESANAN}
          checked={setuju}
          onChange={(e) => {
            ubahSetuju(e.target.checked);
          }}
          {...(galatSetuju === null ? {} : { error: galatSetuju })}
        />
      </div>
    </>
  );
}

function PanelPilihan({
  paket,
  lokasi,
  alamat,
  jumlah,
  statusJumlah,
  ubah,
  terkunci,
}: {
  readonly paket: ButirKatalog | null;
  readonly lokasi: LokasiPesanan;
  readonly alamat: string;
  readonly jumlah: number | null;
  readonly statusJumlah: string | null;
  readonly ubah: (langkah: number) => void;
  readonly terkunci: boolean;
}) {
  const tombolUbah = (langkah: number, apa: string): ReactNode => (
    <Button
      variant="text"
      className="kp-panel-pilihan__ubah"
      disabled={terkunci}
      aria-label={`Ubah ${apa}`}
      onClick={() => {
        ubah(langkah);
      }}
    >
      Ubah
    </Button>
  );
  const status = statusJumlah === null ? undefined : LABEL_STATUS_JUMLAH[statusJumlah];
  return (
    <aside className="kp-panel kp-panel-pilihan" aria-labelledby="judul-panel-pilihan">
      <h2 id="judul-panel-pilihan">Ringkasan pesanan</h2>
      <dl>
        <div>
          <dt>Layanan {tombolUbah(0, "paket")}</dt>
          <dd>{paket?.service_name ?? "-"}</dd>
        </div>
        <div>
          <dt>Rekanan pelaksana</dt>
          <dd>{paket?.partner_name ?? "-"}</dd>
        </div>
        <div>
          <dt>Lokasi {tombolUbah(1, "lokasi")}</dt>
          <dd>
            {labelLokasi(lokasi)}
            {lokasi === "onsite" && alamat.trim() !== "" ? <span className="kp-kecil kp-blok">{alamat.trim()}</span> : null}
          </dd>
        </div>
        <div>
          <dt>Batas peserta layanan</dt>
          <dd>{paket === null ? "-" : teksKapasitas(paket)}</dd>
        </div>
        {jumlah === null ? null : (
          <div className="kp-panel-pilihan__jumlah">
            <dt>Peserta terpilih</dt>
            <dd>
              <strong>{teksJumlahPeserta(jumlah)}</strong>
              {status === undefined ? null : (
                <span className="kp-blok">
                  <Badge tone={status.tone}>{status.label}</Badge>
                </span>
              )}
            </dd>
          </div>
        )}
      </dl>
      <p className="kp-kecil">Harga dan pajak dihitung di langkah Ringkasan. Invoice terbit setelah Anda mengonfirmasi pesanan.</p>
    </aside>
  );
}
