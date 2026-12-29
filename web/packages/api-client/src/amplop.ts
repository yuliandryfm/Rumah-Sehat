// Satu-satunya tempat web membaca format respons API (docs/API-STANDARD.md, ADR-034). Klien layar memakai fungsi di
// sini dan konstanta `RC`; tidak ada yang membaca bidang envelope atau menulis angka kode sendiri.

/** Kode respons yang dipakai layar. `amplop.test.ts` memastikan setiap kode terdaftar di docs/05-response-codes.md. */
export const RC = {
  sukses: "0000",
  dataTidakValid: "1001",
  jenisBerkasTidakDidukung: "1004",
  terlaluBanyakPermintaan: "1006",
  belumLogin: "2001",
  tidakDiizinkan: "2003",
  akunNonaktif: "2004",
  aktivasiDiproses: "2007",
  autentikasiUlang: "2008",
  csrfDitolak: "2005",
  tidakDitemukan: "3001",
  konflikStatus: "3005",
  aksiAkunSendiri: "3101",
  superAdminTerakhir: "3102",
  auditorTerakhir: "3103",
  hrAktifTerakhir: "3105",
  teksPersetujuanBerubah: "3106",
  nibTerdaftar: "3110",
  emailHrDipakai: "3111",
  dokumenTidakDapatDikelola: "3112",
  dokumenBelumLengkap: "3113",
  dokumenBerubah: "3114",
  ajukanUlangBelumLengkap: "3115",
  nibDipakaiAktif: "3116",
  pemulihanPemisahanTugas: "3117",
  pemulihanNomorKantorBaruDiubah: "3118",
  pemulihanBukanPendaftar: "3119",
  pemulihanKonfirmasiRekanDitunggu: "3120",
  pesananMelebihiMaksimal: "3121",
  pesananTarifPajakBelumDiatur: "3122",
  pesananRingkasanBerubah: "3123",
  penagihanBelumAktif: "3124",
  invoicePerusahaanDihapus: "3125",
  pesertaDuplikat: "3126",
  pesertaSudahDiubah: "3127",
  grupNamaDuplikat: "3128",
  grupSudahDiubah: "3129",
  pesananPesertaBerubah: "3131",
  imporPesertaBerubah: "3132",
  pesananSudahDibayar: "3133",
  superAdminHrTerakhir: "3134",
  pengajuanDataLegalTerbuka: "3135",
  undanganTidakBerlaku: "3136",
  undanganEmailBerbeda: "3137",
  batasKirimUlangUndangan: "3138",
  undanganTidakDapatDikirimUlang: "3139",
  mutasiSudahTercatat: "3140",
  alokasiMelebihiMutasi: "3141",
  alokasiMelebihiTagihan: "3142",
  invoiceTidakMenerimaPembayaran: "3143",
  pembalikAlokasiDitolak: "3144",
  masihAdaAlokasi: "3145",
  lintasPerusahaanBelumDikonfirmasi: "3146",
  pemisahanTugasPembayaran: "3147",
  tautanAturUlangVerifikasiTidakBerlaku: "3148",
  emailAkunBaruBerganti: "3149",
  metodeBayarTidakTersedia: "3150",
  pembayaranBelumSiap: "3151",
  instruksiBayarAktif: "3152",
  invoiceTidakDapatDibayar: "3153",
  rekeningSettlementPemasukMemutuskan: "3154",
  biayaMetodeBerubah: "3155",
  penutupanTidakDiizinkan: "3156",
  penutupanMenunggu: "3157",
  idSettlementDipakai: "3158",
  nakesAfiliasiBelumDicatat: "3170",
  nakesIzinBerakhir: "3171",
  nakesBerkasBelumLengkap: "3172",
  nakesSudahDiputuskan: "3173",
  nakesPengajuanBerubah: "3174",
  pesananBelumLunas: "3175",
  nominalRefundBerubah: "3230",
  jadwalSudahDimulai: "3231",
  refundSudahDikirimPenyedia: "3232",
  kewajibanPerluPersetujuan: "3233",
  pembalikanMenunggu: "3234",
  pembalikanPutusanSendiri: "3235",
  penggantiTidakDiizinkan: "3236",
  klaimRefundTidakTersedia: "3237",
  klaimRefundSudahAda: "3238",
  ruangSesiBelumDibuka: "3239",
  sesiSudahBerakhir: "3240",
  fakturPajakMasihBerlaku: "3260",
  kehadiranBelumTersedia: "3290",
  kehadiranSebelumHariLayanan: "3291",
  ringkasanHasilBelumTersedia: "3292",
  ringkasanHasilSebelumHariLayanan: "3293",
  kunciIdempotensiDipakai: "3006",
  nikTerpakai: "3203",
  sudahDiputuskan: "3204",
  pemisahanTugas: "3205",
  kodeLayananDipakai: "3501",
  hargaBerubah: "3502",
  layananMasihDipilih: "3503",
  dataRekananBerubah: "3504",
  penerusanTiketNonaktif: "3702",
  gatewayTimeout: "4001",
  gatewayGagal: "4002",
  galatSistem: "9001",
} as const;

/** Galat satu isian (`errors[]`). Bidang yang tidak berupa teks dilewati. */
export interface GalatIsianApi {
  readonly field: string;
  readonly message: string;
  readonly code: string;
}

/** Isi galat yang sudah disaring; isi respons tidak dipercaya. */
export interface GalatApi {
  readonly kode: string | null;
  readonly pesan: string | null;
  readonly errors: readonly GalatIsianApi[];
}

export interface HalamanApi<T> {
  readonly items: readonly T[];
  readonly hasMore: boolean;
  readonly nextCursor: string | null;
}

function objek(nilai: unknown): Record<string, unknown> {
  return typeof nilai === "object" && nilai !== null && !Array.isArray(nilai) ? (nilai as Record<string, unknown>) : {};
}

const teks = (nilai: unknown): string | null => (typeof nilai === "string" && nilai !== "" ? nilai : null);

/** Galat dari isi respons mana pun (isi yang bukan format API menghasilkan `kode: null`). */
export function bacaGalat(badan: unknown): GalatApi {
  const m = objek(objek(badan)["metadata"]);
  const errors: GalatIsianApi[] = [];
  for (const e of Array.isArray(m["errors"]) ? (m["errors"] as unknown[]) : []) {
    const { field, message, code } = objek(e);
    if (typeof field === "string" && typeof message === "string") errors.push({ field, message, code: teks(code) ?? "" });
  }
  return { kode: teks(m["rc"]), pesan: teks(m["message"]), errors };
}

/** Pesan pertama per isian dari `errors[]`. */
export function pesanPerIsian(galat: GalatApi): Record<string, string> {
  const isian: Record<string, string> = {};
  for (const e of galat.errors) {
    if (!(e.field in isian)) isian[e.field] = e.message;
  }
  return isian;
}

/** `data` dari isi respons sukses. */
export function bacaData(badan: unknown): unknown {
  return objek(badan)["data"];
}

/** Butir daftar dari isi respons, atau `null` bila bentuknya bukan daftar. */
export function bacaDaftar(badan: unknown): readonly unknown[] | null {
  const items = objek(bacaData(badan))["items"];
  return Array.isArray(items) ? (items as unknown[]) : null;
}

/** Butir daftar dari isi respons (kosong bila bentuknya bukan daftar). */
export function bacaItems(badan: unknown): readonly unknown[] {
  return bacaDaftar(badan) ?? [];
}

/** Daftar berpaginasi kursor. */
export function bacaHalaman<T>(badan: unknown): HalamanApi<T> {
  const data = objek(bacaData(badan));
  return { items: bacaItems(badan) as readonly T[], hasMore: data["has_more"] === true, nextCursor: teks(data["next_cursor"]) };
}
