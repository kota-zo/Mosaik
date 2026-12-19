package app.omnichat.ui

import app.omnichat.shown
import app.omnichat.tr
import androidx.compose.foundation.clickable
import androidx.compose.foundation.background
import androidx.compose.ui.draw.clip
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.automirrored.filled.Chat
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material.icons.Icons
import androidx.compose.material3.Button
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.ListItem
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import app.omnichat.Caps
import app.omnichat.Contact
import app.omnichat.Networks
import app.omnichat.Repo
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.launch

/**
 * Contacts of a network plus a live search of its users (usernames, phone numbers),
 * as the official "new chat" screens offer.
 */
@Composable
fun ContactList(
    repo: Repo,
    network: String,
    caps: Caps?,
    query: String,
    selected: Set<String> = emptySet(),
    multi: Boolean = false,
    /** The account the chat starts from ("" when the network has one). */
    account: String = "",
    onPick: (Contact) -> Unit,
) {
    val state = rememberContacts(repo, network, caps, query, account)
    LazyColumn(Modifier.fillMaxWidth()) { contactItems(repo, network, state, selected, multi, onPick) }
}

/** What [contactItems] shows: the contacts found, and why the list is empty. */
class ContactsShown internal constructor(
    val loading: Boolean,
    val shown: List<Contact>,
    val suggestions: Boolean,
    val empty: String,
    /** Loading the contacts or searching failed (for the query typed now): not an empty list. */
    val error: String? = null,
    /** The network's user search for the query typed now hasn't answered yet. */
    val searching: Boolean = false,
)

/** Loads a network's contacts and searches its users for [query] (see [ContactList]). */
@Composable
fun rememberContacts(repo: Repo, network: String, caps: Caps?, query: String, account: String = ""): ContactsShown {
    // All of it belongs to one network's account: another one starts from nothing, never
    // showing the previous one's contacts, results or error.
    var contacts by remember(network, account) { mutableStateOf<List<Contact>?>(null) }
    var contactsError by remember(network, account) { mutableStateOf<String?>(null) }
    var results by remember(network, account) { mutableStateOf<List<Contact>>(emptyList()) }
    // The query [results] and [searchError] answer (null: none yet).
    var searchedFor by remember(network, account) { mutableStateOf<String?>(null) }
    var searchError by remember(network, account) { mutableStateOf<String?>(null) }
    val typed = query.trim()
    val remote = caps?.searchUsers == true && typed.length >= 2
    LaunchedEffect(network, caps, account) {
        contacts = null
        contactsError = null
        // Networks without a contact list (Instagram, Messenger): the people you already talk
        // to, as their own "new message" screen suggests them; search finds everyone else.
        var failure: String? = null
        val loaded = try {
            if (caps?.contacts == true) repo.contacts(network, account)
            else repo.rooms(network).filter { it.isDm && (account.isEmpty() || it.loginId == account) }
                .map { Contact(it.id, it.name, it.avatar, emptyList(), "", it.id) }
        } catch (e: CancellationException) { throw e }
        catch (e: Exception) {
            // Suggestions that didn't load are only missing; a contact list that didn't is an error.
            if (caps?.contacts == true) failure = e.shown
            emptyList()
        }
        ensureActive()
        contactsError = failure
        contacts = loaded
    }
    LaunchedEffect(network, caps, account, typed) {
        if (!remote) { results = emptyList(); searchedFor = null; searchError = null; return@LaunchedEffect }
        // The previous query's results stay on screen until this one's answer replaces them.
        delay(400)
        var failure: String? = null
        val found = try { repo.searchUsers(network, typed, account) }
        catch (e: CancellationException) { throw e }
        catch (e: Exception) { failure = e.shown; emptyList() }
        ensureActive()
        results = found
        searchError = failure
        searchedFor = typed
    }
    val searching = remote && searchedFor != typed
    val error = contactsError ?: searchError.takeIf { remote && searchedFor == typed }
    val q = typed.lowercase()
    val local = contacts.orEmpty().filter { c ->
        q.isEmpty() || c.name.lowercase().contains(q) || c.identifiers.any { it.lowercase().contains(q) }
    }
    val shown = (local + results).distinctBy { it.id }
    return ContactsShown(
        loading = contacts == null,
        shown = shown,
        suggestions = caps != null && caps.contacts != true && local.isNotEmpty(),
        error = error,
        searching = searching,
        empty = when {
            error != null -> error
            caps?.searchUsers == true && q.isEmpty() -> tr("Search for a name or username above.")
            caps?.contacts != true && caps?.searchUsers != true -> tr("Type a phone number or username above.")
            q.isEmpty() -> tr("No contacts yet.")
            else -> tr("No one found.")
        },
    )
}

/** The rows of [ContactList], to put in any lazy list. */
fun LazyListScope.contactItems(
    repo: Repo,
    network: String,
    state: ContactsShown,
    selected: Set<String> = emptySet(),
    multi: Boolean = false,
    onPick: (Contact) -> Unit,
) {
    if (state.suggestions) item(key = "contacts-suggestions") {
        Text(tr("Suggestions"), style = MaterialTheme.typography.titleSmall, fontWeight = androidx.compose.ui.text.font.FontWeight.SemiBold, modifier = Modifier.padding(start = 16.dp, top = 12.dp, bottom = 4.dp))
    }
    if (state.loading) item(key = "contacts-loading") { SkeletonRows(rows = 6, avatar = 40.dp) }
    items(state.shown, key = { it.id }) { c ->
        ListItem(
            headlineContent = { Text(c.name.ifEmpty { c.identifiers.firstOrNull()?.let(::prettyIdentifier) ?: c.id }) },
            supportingContent = { c.identifiers.firstOrNull()?.let { Text(prettyIdentifier(it)) } },
            leadingContent = { Avatar(repo, c.name, c.avatar, network, 40.dp) },
            trailingContent = if (multi) ({ Checkbox(checked = c.id in selected, onCheckedChange = { onPick(c) }) }) else null,
            colors = ListItemDefaults.colors(containerColor = androidx.compose.ui.graphics.Color.Transparent),
            modifier = Modifier.clickable { onPick(c) },
        )
    }
    // Discreet: the network's search is still running, its results will come below.
    if (state.searching) item(key = "contacts-searching") {
        Box(Modifier.fillMaxWidth().padding(12.dp), contentAlignment = Alignment.Center) {
            CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
        }
    }
    state.error?.let { e ->
        item(key = "contacts-error") {
            Text(e, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error, modifier = Modifier.padding(16.dp))
        }
    }
    // Empty only once nothing is loading or searching, and nothing failed.
    if (!state.loading && !state.searching && state.error == null && state.shown.isEmpty()) item(key = "contacts-empty") {
        Text(state.empty, style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(16.dp))
    }
}

/** Picks one contact (used to add someone to a group). */
@Composable
fun ContactPickerDialog(repo: Repo, network: String, title: String, close: () -> Unit, pick: (Contact) -> Unit) {
    var query by remember { mutableStateOf("") }
    var caps by remember { mutableStateOf<Caps?>(null) }
    LaunchedEffect(network) { caps = runCatching { repo.capabilities(network) }.getOrNull() }
    MosaikSheet(title = title, onDismiss = close) {
        SheetCard { SheetField(query, { query = it }, placeholder = tr("Search")) }
        Box(Modifier.padding(top = 8.dp).heightIn(max = 420.dp)) { ContactList(repo, network, caps, query, onPick = pick) }
    }
}

/**
 * New chat or new group on any connected network: contacts, user search, or a phone
 * number / username typed in.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun NewChatScreen(repo: Repo, fixedNetwork: String = "", back: () -> Unit, openRoom: (String) -> Unit, openAccounts: () -> Unit = {}) =
    // From an app's tab: that app's own screen, in its look; from "All": every network.
    SkinTheme(fixedNetwork) { NewChatContent(repo, fixedNetwork, back, openRoom, openAccounts) }

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun NewChatContent(repo: Repo, fixedNetwork: String, back: () -> Unit, openRoom: (String) -> Unit, openAccounts: () -> Unit) {
    val scope = rememberCoroutineScope()
    var networks by remember { mutableStateOf<List<String>>(emptyList()) }
    var network by remember { mutableStateOf("") }
    // Each network's accounts; with several, the chat starts from the one picked.
    var logins by remember { mutableStateOf<Map<String, List<app.omnichat.Login>>>(emptyMap()) }
    var account by remember { mutableStateOf("") }
    var caps by remember { mutableStateOf<Caps?>(null) }
    // The network [caps] are of: right after switching, they are still the previous one's.
    var capsNetwork by remember { mutableStateOf("") }
    var query by remember { mutableStateOf("") }
    var group by remember { mutableStateOf(false) }
    val chosen = remember { mutableStateListOf<Contact>() }
    var groupName by remember { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }

    LaunchedEffect(Unit) {
        val all = runCatching { repo.networks() }.getOrDefault(emptyList()).filter { n -> n.logins.isNotEmpty() }
        logins = all.associate { it.id to it.logins }
        networks = all
            .map { it.id }
            .let { all -> if (fixedNetwork.isNotEmpty()) all.filter { it == fixedNetwork } else all }
        if (network.isEmpty()) network = networks.firstOrNull().orEmpty()
    }
    LaunchedEffect(network, logins) {
        // The default account first (chosen on the Accounts screen), else the first one.
        account = logins[network]?.takeIf { it.size > 1 }?.let { l -> l.firstOrNull { it.isDefault } ?: l.first() }?.id.orEmpty()
    }
    LaunchedEffect(network) {
        caps = null
        capsNetwork = network
        error = null
        chosen.clear()
        if (network.isNotEmpty()) {
            val loaded = try { repo.capabilities(network) }
            catch (e: CancellationException) { throw e }
            catch (e: Exception) { error = e.shown; null }
            ensureActive()
            caps = loaded
        }
    }
    // Until the network's own capabilities and account are set, nothing is loaded or searched:
    // never this network with the previous one's account or capabilities.
    val networkLogins = logins[network].orEmpty()
    val accountReady = if (networkLogins.size > 1) networkLogins.any { it.id == account } else account.isEmpty()
    val readyCaps = caps.takeIf { capsNetwork == network && accountReady }
    val context = androidx.compose.ui.platform.LocalContext.current
    // A number typed as people write it ("079 123 45 67", "06.12…", "0041…") is sent in the
    // international form the networks look up, as WhatsApp's own field accepts it.
    val typed = query.trim()
    val number = if ((network == "whatsapp" || network == "signal") && phoneLike.matches(typed)) internationalNumber(context, typed) else null
    fun open(identifier: String) {
        busy = true
        scope.launch {
            runCatching { repo.startChat(network, identifier, account) }
                .onSuccess { openRoom(it) }
                .onFailure { error = it.shown }
            busy = false
        }
    }

    val contacts = rememberContacts(repo, network, readyCaps, query, account)
    val groupToggle: (@Composable () -> Unit)? = if (readyCaps?.createGroup == true) {
        { TextButton(onClick = { group = !group; chosen.clear() }) { Text(if (group) tr("Single chat") else tr("New group")) } }
    } else null
    LargeTitlePage(
        title = if (group) tr("New group") else if (fixedNetwork == "instagram") tr("New message") else tr("New chat"),
        back = back, grouped = false, trailing = groupToggle,
    ) {
        item(key = "new-chat-top") { Column(Modifier.fillMaxWidth()) {
            if (fixedNetwork.isEmpty()) Row(Modifier.horizontalScroll(rememberScrollState()).padding(horizontal = 12.dp), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                networks.forEach { n -> FilterChip(selected = n == network, onClick = { network = n }, label = { Text(Networks.name(n)) }) }
            }
            // Several accounts on this network: which one writes.
            logins[network]?.takeIf { it.size > 1 }?.let { accounts ->
                Row(Modifier.horizontalScroll(rememberScrollState()).padding(horizontal = 12.dp), horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                    Text(tr("From"), style = MaterialTheme.typography.labelLarge)
                    accounts.forEach { l -> FilterChip(selected = l.id == account, onClick = { account = l.id; chosen.clear() }, label = { Text(l.name.ifEmpty { l.id }) }) }
                }
            }
            if (networks.isEmpty()) Column(Modifier.fillMaxWidth().padding(24.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                Text(
                    if (fixedNetwork.isNotEmpty()) tr("Connect your %1\$s account to start chatting.", Networks.name(fixedNetwork))
                    else tr("Connect an account to start chatting."),
                    style = MaterialTheme.typography.bodyLarge,
                    textAlign = androidx.compose.ui.text.style.TextAlign.Center,
                )
                androidx.compose.material3.Button(onClick = openAccounts, modifier = Modifier.padding(top = 12.dp)) { Text(tr("Connect an account")) }
            }
            // No account yet: only the way to connect one, no search that can't find anyone.
            if (networks.isNotEmpty()) OutlinedTextField(
                value = query, onValueChange = { query = it }, singleLine = true,
                placeholder = { Text(if (network == "whatsapp" || network == "signal") tr("Name or phone number (+33…)") else tr("Name or username")) },
                modifier = Modifier.fillMaxWidth().padding(12.dp),
            )
            if (group) {
                OutlinedTextField(
                    value = groupName, onValueChange = { groupName = it }, singleLine = true, placeholder = { Text(tr("Group name")) },
                    modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp),
                )
                Row(Modifier.fillMaxWidth().padding(12.dp), verticalAlignment = Alignment.CenterVertically) {
                    Text(tr("%1\$s selected", chosen.size), modifier = Modifier.weight(1f))
                    Button(enabled = chosen.isNotEmpty() && !busy, onClick = {
                        busy = true
                        scope.launch {
                            runCatching { repo.createGroup(network, groupName, chosen.map { it.id }, account) }
                                .onSuccess { if (it.isNotEmpty()) openRoom(it) else back() }
                                .onFailure { error = it.shown }
                            busy = false
                        }
                    }) { Text(tr("Create")) }
                }
            } else if (typed.length >= 3 && readyCaps?.startChat == true) {
                // Anyone, even never talked to: their number (or username) is enough.
                androidx.compose.material3.ListItem(
                    headlineContent = { Text(tr("Message %1\$s", number ?: typed)) },
                    supportingContent = if (number != null) ({ Text(tr("Start a chat with this number")) }) else null,
                    leadingContent = {
                        Box(Modifier.size(40.dp).clip(androidx.compose.foundation.shape.CircleShape).background(LocalSkin.current.accent), contentAlignment = Alignment.Center) {
                            Icon(Icons.AutoMirrored.Filled.Chat, contentDescription = null, tint = androidx.compose.ui.graphics.Color.White, modifier = Modifier.size(20.dp))
                        }
                    },
                    modifier = Modifier.clickable(enabled = !busy) { open(number ?: typed) },
                )
            }
            error?.let { Text(it, color = MaterialTheme.colorScheme.error, modifier = Modifier.padding(horizontal = 16.dp)) }
            if (busy) Box(Modifier.fillMaxWidth().padding(8.dp), contentAlignment = Alignment.Center) { CircularProgressIndicator() }
        } }
        if (network.isNotEmpty()) {
            contactItems(repo, network, contacts, selected = chosen.map { it.id }.toSet(), multi = group) { c ->
                if (group) {
                    if (chosen.any { it.id == c.id }) chosen.removeAll { it.id == c.id } else chosen.add(c)
                } else if (c.dmRoom.isNotEmpty()) {
                    openRoom(c.dmRoom)
                } else {
                    open(c.mxid.ifEmpty { c.id })
                }
            }
        }
    }
}

private val phoneLike = Regex("^[+0-9][0-9 ().\\-/]{5,}$")

/** "+41791234567" from what was typed; a national number takes the phone's country code. */
internal fun internationalNumber(context: android.content.Context, typed: String): String {
    var digits = typed.filter { it.isDigit() || it == '+' }
    if (digits.startsWith("00")) digits = "+" + digits.drop(2)
    if (digits.startsWith("+")) return digits
    val tm = context.getSystemService(android.telephony.TelephonyManager::class.java)
    val iso = (tm?.simCountryIso?.ifEmpty { null } ?: tm?.networkCountryIso?.ifEmpty { null } ?: java.util.Locale.getDefault().country).lowercase()
    val code = callingCodes[iso] ?: return digits
    return "+" + code + digits.removePrefix("0")
}

private val callingCodes = mapOf(
    "ch" to "41", "fr" to "33", "be" to "32", "lu" to "352", "de" to "49", "at" to "43", "it" to "39", "es" to "34",
    "pt" to "351", "nl" to "31", "gb" to "44", "ie" to "353", "us" to "1", "ca" to "1", "ma" to "212", "dz" to "213",
    "tn" to "216", "sn" to "221", "ci" to "225", "cm" to "237", "cd" to "243", "tr" to "90", "pl" to "48", "se" to "46",
    "no" to "47", "dk" to "45", "fi" to "358", "gr" to "30", "ro" to "40", "br" to "55", "mx" to "52", "in" to "91",
)
