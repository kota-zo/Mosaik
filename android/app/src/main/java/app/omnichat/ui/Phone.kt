package app.omnichat.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import app.omnichat.tr
import java.util.Locale

/*
 * Phone numbers for the logins (WhatsApp, Telegram, Signal…): the country is picked next to
 * the field, as WhatsApp does, so a number typed the local way (079…, 06…) gets the right
 * country code whatever the phone's SIM. Without it a Swiss number typed on a French phone
 * became +33 79…, and WhatsApp gave no code for it.
 */

/** International format: digits with one leading +. A number with + or 00 stays as typed; any
 *  other is a number of [country] (ISO code): its trunk 0 (or Russia's 8) goes, unless the
 *  country keeps it after its code (Italy…), and the country code comes in front. */
internal fun normalizePhone(raw: String, country: String = ""): String {
    val digits = raw.filter { it.isDigit() }
    if (digits.isEmpty()) return raw.trim()
    val t = raw.trim()
    if (t.startsWith("+") || digits.startsWith("00")) return "+" + digits.removePrefix("00")
    val iso = country.uppercase()
    val code = DIAL_CODES[iso] ?: return "+$digits"
    return when {
        digits.startsWith("0") && iso !in KEEPS_ZERO -> "+" + code + digits.trimStart('0')
        digits.startsWith("0") -> "+$code$digits"
        // Russia and Kazakhstan: 8 912 345 67 89 the local way.
        code == "7" && digits.length == 11 && digits.startsWith("8") -> "+7" + digits.drop(1)
        // Already with its country code, without the + (33612345678): long enough to be one.
        digits.startsWith(code) && digits.length >= code.length + 9 -> "+$digits"
        else -> "+$code$digits"
    }
}

/** The countries whose numbers keep their leading 0 after the country code. */
private val KEEPS_ZERO = setOf("IT", "SM", "VA", "CI", "CG")

/** The phone's country (SIM, then network, then region settings), as an ISO code. */
internal fun phoneCountry(context: android.content.Context): String {
    val tm = context.getSystemService(android.telephony.TelephonyManager::class.java)
    return listOf(tm?.simCountryIso, tm?.networkCountryIso, Locale.getDefault().country)
        .firstOrNull { !it.isNullOrBlank() }.orEmpty().uppercase()
}

/** A country's flag, from its two letters. */
internal fun countryFlag(iso: String): String =
    if (iso.length != 2 || !iso.all { it in 'A'..'Z' }) "" else iso.map { String(Character.toChars(0x1F1E6 + (it - 'A'))) }.joinToString("")

/** A country's name in the app's language. */
internal fun countryName(iso: String): String = Locale("", iso).getDisplayCountry(Locale.getDefault()).ifBlank { iso }

/** The country button next to a phone field: flag and code; a tap opens the list. */
@Composable
internal fun PhoneCountryButton(country: String, onPick: (String) -> Unit) {
    val skin = LocalSkin.current
    var open by remember { mutableStateOf(false) }
    val code = DIAL_CODES[country]
    Text(
        if (code != null) "${countryFlag(country)} +$code ▾" else "🌐 ▾",
        style = MaterialTheme.typography.bodyLarge,
        fontWeight = FontWeight.Medium,
        color = skin.text,
        modifier = Modifier.padding(end = 10.dp).clip(RoundedCornerShape(8.dp)).clickable { open = true }.padding(horizontal = 4.dp, vertical = 2.dp),
    )
    if (open) CountryPicker(country, onPick = { onPick(it); open = false }, dismiss = { open = false })
}

@Composable
private fun CountryPicker(current: String, onPick: (String) -> Unit, dismiss: () -> Unit) {
    val skin = LocalSkin.current
    var query by remember { mutableStateOf("") }
    val all = remember { DIAL_CODES.keys.map { it to countryName(it) }.sortedBy { it.second.lowercase() } }
    val q = query.trim().removePrefix("+").lowercase()
    val shown = if (q.isEmpty()) all else all.filter { (iso, name) -> name.lowercase().contains(q) || DIAL_CODES[iso]!!.startsWith(q) || iso.lowercase() == q }
    MosaikSheet(title = tr("Country"), onDismiss = dismiss) { sheet ->
        SheetCard(Modifier.padding(horizontal = 16.dp)) {
            SheetField(query, { query = it }, placeholder = tr("Search"), keyboard = KeyboardType.Text)
        }
        LazyColumn(Modifier.fillMaxWidth().heightIn(max = 480.dp).padding(top = 8.dp)) {
            items(shown, key = { it.first }) { (iso, name) ->
                Row(
                    Modifier.fillMaxWidth().clickable { sheet.close { onPick(iso) } }.padding(horizontal = 20.dp, vertical = 12.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(countryFlag(iso), style = MaterialTheme.typography.bodyLarge, modifier = Modifier.padding(end = 12.dp))
                    Column(Modifier.weight(1f)) {
                        Text(name, color = skin.text, style = MaterialTheme.typography.bodyLarge, fontWeight = if (iso == current) FontWeight.SemiBold else FontWeight.Normal)
                    }
                    Text("+${DIAL_CODES[iso]}", color = skin.textDim, style = MaterialTheme.typography.bodyMedium)
                }
            }
        }
    }
}

/** Country codes by ISO code. */
internal val DIAL_CODES = mapOf(
    "AF" to "93", "AL" to "355", "DZ" to "213", "AD" to "376", "AO" to "244", "AG" to "1", "AR" to "54",
    "AM" to "374", "AW" to "297", "AU" to "61", "AT" to "43", "AZ" to "994", "BS" to "1", "BH" to "973",
    "BD" to "880", "BB" to "1", "BY" to "375", "BE" to "32", "BZ" to "501", "BJ" to "229", "BM" to "1",
    "BT" to "975", "BO" to "591", "BA" to "387", "BW" to "267", "BR" to "55", "BN" to "673", "BG" to "359",
    "BF" to "226", "BI" to "257", "KH" to "855", "CM" to "237", "CA" to "1", "CV" to "238", "KY" to "1",
    "CF" to "236", "TD" to "235", "CL" to "56", "CN" to "86", "CO" to "57", "KM" to "269", "CG" to "242",
    "CD" to "243", "CR" to "506", "CI" to "225", "HR" to "385", "CU" to "53", "CW" to "599", "CY" to "357",
    "CZ" to "420", "DK" to "45", "DJ" to "253", "DM" to "1", "DO" to "1", "EC" to "593", "EG" to "20",
    "SV" to "503", "GQ" to "240", "ER" to "291", "EE" to "372", "SZ" to "268", "ET" to "251", "FO" to "298",
    "FJ" to "679", "FI" to "358", "FR" to "33", "GF" to "594", "PF" to "689", "GA" to "241", "GM" to "220",
    "GE" to "995", "DE" to "49", "GH" to "233", "GI" to "350", "GR" to "30", "GL" to "299", "GD" to "1",
    "GP" to "590", "GU" to "1", "GT" to "502", "GN" to "224", "GW" to "245", "GY" to "592", "HT" to "509",
    "HN" to "504", "HK" to "852", "HU" to "36", "IS" to "354", "IN" to "91", "ID" to "62", "IR" to "98",
    "IQ" to "964", "IE" to "353", "IL" to "972", "IT" to "39", "JM" to "1", "JP" to "81", "JO" to "962",
    "KZ" to "7", "KE" to "254", "KI" to "686", "XK" to "383", "KW" to "965", "KG" to "996", "LA" to "856",
    "LV" to "371", "LB" to "961", "LS" to "266", "LR" to "231", "LY" to "218", "LI" to "423", "LT" to "370",
    "LU" to "352", "MO" to "853", "MG" to "261", "MW" to "265", "MY" to "60", "MV" to "960", "ML" to "223",
    "MT" to "356", "MH" to "692", "MQ" to "596", "MR" to "222", "MU" to "230", "YT" to "262", "MX" to "52",
    "FM" to "691", "MD" to "373", "MC" to "377", "MN" to "976", "ME" to "382", "MA" to "212", "MZ" to "258",
    "MM" to "95", "NA" to "264", "NR" to "674", "NP" to "977", "NL" to "31", "NC" to "687", "NZ" to "64",
    "NI" to "505", "NE" to "227", "NG" to "234", "KP" to "850", "MK" to "389", "NO" to "47", "OM" to "968",
    "PK" to "92", "PW" to "680", "PS" to "970", "PA" to "507", "PG" to "675", "PY" to "595", "PE" to "51",
    "PH" to "63", "PL" to "48", "PT" to "351", "PR" to "1", "QA" to "974", "RE" to "262", "RO" to "40",
    "RU" to "7", "RW" to "250", "KN" to "1", "LC" to "1", "PM" to "508", "VC" to "1", "WS" to "685",
    "SM" to "378", "ST" to "239", "SA" to "966", "SN" to "221", "RS" to "381", "SC" to "248", "SL" to "232",
    "SG" to "65", "SX" to "1", "SK" to "421", "SI" to "386", "SB" to "677", "SO" to "252", "ZA" to "27",
    "KR" to "82", "SS" to "211", "ES" to "34", "LK" to "94", "SD" to "249", "SR" to "597", "SE" to "46",
    "CH" to "41", "SY" to "963", "TW" to "886", "TJ" to "992", "TZ" to "255", "TH" to "66", "TL" to "670",
    "TG" to "228", "TO" to "676", "TT" to "1", "TN" to "216", "TR" to "90", "TM" to "993", "TC" to "1",
    "TV" to "688", "UG" to "256", "UA" to "380", "AE" to "971", "GB" to "44", "US" to "1", "UY" to "598",
    "UZ" to "998", "VU" to "678", "VA" to "379", "VE" to "58", "VN" to "84", "VG" to "1", "VI" to "1",
    "YE" to "967", "ZM" to "260", "ZW" to "263",
)
