package app.omnichat.ui

import androidx.compose.animation.animateContentSize
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.CardGiftcard
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.WorkspacePremium
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import app.omnichat.Premium
import app.omnichat.Prefs
import app.omnichat.tr
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch

/**
 * What the paid plans add, shown where it is used: the tag of the plan it needs beside a paid
 * feature ([PlanTag], only while the plan lacks it), and a short sheet when a locked one is
 * touched (what it does, the plan that has it, its price or free trial), which leads to the
 * plans. Besides that, the plans are offered once, after a few days of real use, and never
 * again: no banner, no repeated prompt.
 */
object Upsell {
    /** A paid feature as the sheet presents it: name, what it gives, the plan that has it. */
    enum class Perk(val title: String, val text: String, val tier: Int) {
        SCHEDULED("Scheduled messages", "Write now, Mosaik sends it at the time you pick.", Premium.PLUS),
        REMINDERS("Reminders", "Mosaik reminds you of a message when you want, so nothing slips.", Premium.PLUS),
        SNAP_AUTO_SAVE("Auto-save Snapchat chats", "Automatically save incoming Snapchat messages in the chat without tapping each one.", Premium.PLUS),
        ACCOUNTS("Several accounts per network", "Personal and work side by side: up to 3 accounts per network with Plus, as many as you like with Premium.", Premium.PLUS),
        GHOST_READ("Read without being seen", "Hide read receipts and \"typing…\" across WhatsApp, Instagram, Snapchat, Telegram and Discord.", Premium.PLUS),
        KEEP_DELETED("See deleted messages", "Messages others delete stay visible for you, with their photos and videos.", Premium.PREMIUM),
        GHOST("Full ghost mode", "Not shown online on WhatsApp, stories and statuses watched unseen, Snaps and view once media opened without the sender knowing. Premium also keeps the messages others delete.", Premium.PREMIUM),
        SAVE_MEDIA("Save photos, videos & Snaps silently", "Save any photo, video, story, or disappearing Snap to your gallery without notifying the sender.", Premium.PREMIUM),
        ACTIVITY("Contact activity", "See who started typing then stopped, and when they were online.", Premium.PREMIUM),
        TRANSCRIBE("Voice messages to text", "Read voice messages instead of listening to them. Everything happens on your phone: no sound and no text leaves it.", Premium.PREMIUM),
        SHIELD("Extra Privacy", "Links and photos cleaned of what tracks you, no trackers, locked chats, and nothing collected about you at all. With everything in Premium.", Premium.PRIVACY),
        QUICK_REPLIES("Quick replies", "Keep the texts you write often and send them with a shortcut, with each person's name filled in.", Premium.PLUS),
        BROADCAST("Group messages", "Write once to a whole folder: each receives it in their own chat, with their name. Then see who got it and who answered.", Premium.PREMIUM),
        FOLLOW_UPS("Follow-ups", "See who waits for your answer and who never answered you, and write to them again in a touch.", Premium.PLUS),
        CARDS("Client cards", "A status, the company, the e-mail, the phone and your notes for each person, and all of it as a spreadsheet.", Premium.PREMIUM),
        AWAY("Away message", "Mosaik answers for you outside your working hours, once per person.", Premium.PREMIUM),
        STATS("Statistics", "Messages received and sent, how long you take to answer, your busiest hours and chats.", Premium.PREMIUM),
        AUDIENCE("My audience", "Your own Instagram account: who came, who left, who doesn't follow back, kept on your phone.", Premium.PREMIUM),
        OFFER("Mosaik Plus and Premium", "", Premium.PLUS),
    }

    /** The feature whose sheet is open (null: none). */
    val asked = MutableStateFlow<Perk?>(null)

    /** The plan the plans screen opens on ("plus" or "premium"; "" for none in particular). */
    var focus by mutableStateOf("")

    /** Shows the sheet of a locked feature. */
    fun ask(perk: Perk) {
        asked.value = perk
    }

    /** Whether the current plan has this feature (the sheet is shown when it hasn't). */
    fun has(perk: Perk): Boolean = Premium.state.value.level >= perk.tier

    /** Runs [block] when the plan has [perk], else shows its sheet. */
    inline fun gate(perk: Perk, block: () -> Unit) {
        if (has(perk)) block() else ask(perk)
    }

    private var plansCache: List<Premium.Plan>? = null
    fun cachedPlans(): List<Premium.Plan> = plansCache.orEmpty()
    suspend fun plans(): List<Premium.Plan> = plansCache ?: Premium.plans().also { if (it.isNotEmpty()) plansCache = it }
}

/** Hints already counted in this run of the app (one count per feature, not per message). */
private val hintsCounted = mutableSetOf<Upsell.Perk>()

/**
 * A paid feature offered where it is wanted, in the message itself: a deleted message ("Premium
 * keeps them"), a view once photo ("open it without them knowing"). A tap opens its sheet.
 * Nothing while the plan has it.
 */
@Composable
fun PremiumHint(perk: Upsell.Perk, text: String, modifier: Modifier = Modifier) {
    val tier = lockedTier(perk)
    if (tier == 0 || Premium.state.collectAsState().value.dev) return
    LaunchedEffect(perk) { if (hintsCounted.add(perk)) app.omnichat.Analytics.track("upsell_hint", perk.name.lowercase()) }
    Row(
        modifier.padding(top = 4.dp).clip(RoundedCornerShape(8.dp))
            .clickable { app.omnichat.Analytics.track("upsell_hint_clicked", perk.name.lowercase()); Upsell.ask(perk) }
            .padding(vertical = 2.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(text, style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.primary, fontWeight = FontWeight.SemiBold)
        Spacer(Modifier.width(6.dp))
        PlanTag(tier)
    }
}

/**
 * The former colours of Extra Privacy, Plus and Premium. Kept for callers elsewhere; the sale
 * screens and tags now use one solid accent (the theme's primary), without gradients.
 */
val PrivacyGradient = listOf(Color(0xFF0B8F6A), Color(0xFF19C37D))
val PlusGradient = listOf(Color(0xFF3A7BFF), Color(0xFF00C2FF))
val PremiumGradient = listOf(Color(0xFF6D5BFF), Color(0xFFB04DFF), Color(0xFFFF5A8A))

/** A plan's colours: the same on its tag, its sheet and its card on the plans screen. */
fun planGradient(tier: Int): List<Color> = when {
    tier >= Premium.PRIVACY -> PrivacyGradient
    tier == Premium.PREMIUM -> PremiumGradient
    else -> PlusGradient
}

/** The plan a feature needs while the current plan lacks it, else 0 (follows plan changes). */
@Composable
fun lockedTier(perk: Upsell.Perk): Int =
    if (Premium.state.collectAsState().value.level < perk.tier) perk.tier else 0

/**
 * The one mark of a paid feature, the same on every screen: the name of the plan it needs
 * (PLUS, PREMIUM, EXTRA PRIVACY), a quiet tint of the accent, right-aligned before the row's control.
 * Shown only while the plan lacks the feature; [tier] 0 shows nothing.
 */
@Composable
fun PlanTag(tier: Int, modifier: Modifier = Modifier) {
    if (tier <= Premium.FREE) return
    val label = when {
        tier >= Premium.PRIVACY -> tr("EXTRA PRIVACY")
        tier == Premium.PREMIUM -> tr("PREMIUM")
        else -> tr("PLUS")
    }
    val accent = MaterialTheme.colorScheme.primary
    Box(
        modifier.clip(RoundedCornerShape(6.dp))
            .background(accent.copy(alpha = 0.12f))
            .padding(horizontal = 6.dp, vertical = 1.dp),
    ) { Text(label, color = accent, style = MaterialTheme.typography.labelSmall, fontWeight = FontWeight.SemiBold, maxLines = 1, softWrap = false) }
}

/**
 * Over every screen: the sheet of a locked feature, and the one-time offer (a few days after
 * the first account works, on the inbox, never twice).
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun UpsellHost(onInbox: Boolean, hasAccount: suspend () -> Boolean, openPlans: () -> Unit, openInvite: () -> Unit) {
    val context = LocalContext.current
    val state by Premium.state.collectAsState()
    val perk by Upsell.asked.collectAsState()
    // The prices are read ahead, so a sheet shows them as it opens (not a moment later).
    LaunchedEffect(state.plansUrl) { if (state.plansUrl.isNotEmpty() && state.level < Premium.PRIVACY) Upsell.plans() }
    LaunchedEffect(onInbox, state.level, state.dev) {
        if (!onInbox || state.dev || state.level != Premium.FREE || Prefs.offerShown(context)) return@LaunchedEffect
        if (System.currentTimeMillis() - Prefs.firstSeen(context) < 3 * 86_400_000L) return@LaunchedEffect
        delay(4000) // not over the inbox as it opens
        if (!hasAccount()) return@LaunchedEffect
        Prefs.setOfferShown(context)
        Upsell.ask(Upsell.Perk.OFFER)
    }
    val p = perk ?: return
    val sheet = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    val scope = androidx.compose.runtime.rememberCoroutineScope()
    var plans by remember { mutableStateOf(Upsell.cachedPlans()) }
    LaunchedEffect(p) {
        app.omnichat.Analytics.upsellShown(p.name.lowercase())
        plans = Upsell.plans()
    }
    val tierName = when (p.tier) { Premium.PRIVACY -> "privacy"; Premium.PREMIUM -> "premium"; else -> "plus" }
    val monthly = plans.firstOrNull { it.id == "${tierName}_monthly" }
    // A free trial only for a phone that never had a plan (as on the plans screen).
    val hadPlan = state.active || state.dev || state.key.isNotEmpty()
    val trial = if (hadPlan) 0 else plans.filter { it.tier == tierName }.maxOfOrNull { it.trialDays } ?: 0
    val accent = MaterialTheme.colorScheme.primary
    val muted = MaterialTheme.colorScheme.onSurfaceVariant
    var allPerks by remember(p) { mutableStateOf(false) }
    // Premium for free by inviting friends (not Extra Privacy, which the gift doesn't hold): the
    // two choices side by side at most once a day, else a small link under the plans.
    val ref by app.omnichat.Referral.state.collectAsState()
    val free = p.tier <= Premium.PREMIUM && app.omnichat.Referral.canEarnPremium()
    val twoChoices = remember(p) { free && app.omnichat.Referral.gateOfferDue(context) }
    LaunchedEffect(p, twoChoices) { if (twoChoices) app.omnichat.Referral.gateOffered(context) }
    fun dismissSheet(after: () -> Unit = {}) {
        scope.launch {
            runCatching { sheet.hide() }
            Upsell.asked.value = null
            after()
        }
    }
    ModalBottomSheet(onDismissRequest = { Upsell.asked.value = null }, sheetState = sheet) {
        Column(
            Modifier.fillMaxWidth().padding(horizontal = 24.dp).padding(bottom = 16.dp).navigationBarsPadding(),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            Box(
                Modifier.size(44.dp).clip(RoundedCornerShape(12.dp)).background(accent.copy(alpha = 0.12f)),
                contentAlignment = Alignment.Center,
            ) { Icon(Icons.Default.WorkspacePremium, contentDescription = null, tint = accent, modifier = Modifier.size(24.dp)) }
            Spacer(Modifier.height(12.dp))
            Text(tr(p.title), style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.SemiBold, textAlign = TextAlign.Center)
            if (p == Upsell.Perk.OFFER) {
                Text(
                    tr("You've been using Mosaik for a few days. Here is what the plans add, if you need it."),
                    style = MaterialTheme.typography.bodyMedium, color = muted,
                    textAlign = TextAlign.Center, modifier = Modifier.padding(top = 6.dp, bottom = 8.dp),
                )
                // Three of them, the rest on demand.
                val perks = listOf(Upsell.Perk.ACCOUNTS, Upsell.Perk.GHOST_READ, Upsell.Perk.SCHEDULED, Upsell.Perk.GHOST)
                Column(
                    Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp))
                        .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f))
                        .animateContentSize().padding(horizontal = 14.dp, vertical = 10.dp),
                ) {
                    (if (allPerks) perks else perks.take(3)).forEach { item ->
                        Row(Modifier.fillMaxWidth().padding(vertical = 4.dp), verticalAlignment = Alignment.Top) {
                            Icon(Icons.Default.Check, contentDescription = null, tint = accent, modifier = Modifier.padding(top = 2.dp).size(16.dp))
                            Column(Modifier.padding(start = 10.dp)) {
                                Text(tr(item.title), style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.SemiBold)
                                Text(tr(item.text), style = MaterialTheme.typography.bodySmall, color = muted)
                            }
                        }
                    }
                    if (perks.size > 3) Text(
                        if (allPerks) tr("Show less") else tr("Show all") + " (${perks.size})",
                        color = accent, style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.SemiBold,
                        modifier = Modifier.padding(top = 2.dp).clip(RoundedCornerShape(8.dp)).clickable { allPerks = !allPerks }
                            .padding(vertical = 6.dp, horizontal = 2.dp),
                    )
                }
            } else {
                Text(
                    tr(p.text), style = MaterialTheme.typography.bodyMedium, color = muted,
                    textAlign = TextAlign.Center, modifier = Modifier.padding(top = 6.dp),
                )
            }
            Spacer(Modifier.height(14.dp))
            // The plan that has it and its real monthly price (with an offer, the usual one struck through).
            Row(horizontalArrangement = Arrangement.Center, verticalAlignment = Alignment.CenterVertically) {
                Text(
                    when (p.tier) { Premium.PRIVACY -> tr("Included in Extra Privacy"); Premium.PREMIUM -> tr("Included in Premium"); else -> tr("Included in Plus") },
                    color = accent, fontWeight = FontWeight.SemiBold, style = MaterialTheme.typography.labelLarge,
                    modifier = Modifier.clip(RoundedCornerShape(6.dp)).background(accent.copy(alpha = 0.12f)).padding(horizontal = 8.dp, vertical = 3.dp),
                )
                if (monthly != null) Text(
                    tr("from %1\$s a month", money(if (monthly.hasPromo) monthly.firstAmount else monthly.amount, monthly.currency)),
                    style = MaterialTheme.typography.labelLarge, modifier = Modifier.padding(start = 10.dp),
                )
                if (monthly != null && monthly.hasPromo) Text(
                    money(monthly.amount, monthly.currency),
                    style = MaterialTheme.typography.labelLarge, color = muted,
                    textDecoration = androidx.compose.ui.text.style.TextDecoration.LineThrough,
                    modifier = Modifier.padding(start = 6.dp),
                )
            }
            if (monthly != null && monthly.hasPromo) PromoBadge(monthly, accent, Modifier.padding(top = 10.dp))
            if (trial > 0) Text(
                tr("Free for %1\$s days, then cancel any time.", trial),
                style = MaterialTheme.typography.bodySmall, color = muted, modifier = Modifier.padding(top = 8.dp),
            )
            Spacer(Modifier.height(16.dp))
            if (twoChoices) {
                // First choice: free, by sharing the invitation link right away.
                Button(
                    onClick = {
                        app.omnichat.Analytics.track("feature_used", "invite_from_upsell")
                        dismissSheet { app.omnichat.Referral.share(context) }
                    },
                    modifier = Modifier.fillMaxWidth().height(48.dp),
                    shape = RoundedCornerShape(12.dp),
                    colors = ButtonDefaults.buttonColors(containerColor = accent),
                ) {
                    Icon(Icons.Default.CardGiftcard, contentDescription = null, modifier = Modifier.size(18.dp))
                    Spacer(Modifier.width(8.dp))
                    Text(tr("Get it free by inviting friends"), fontWeight = FontWeight.SemiBold)
                }
                Text(
                    tr("%1\$s days of Premium for each friend who uses Mosaik on %2\$s days.", ref.referrerDays, ref.needDays),
                    style = MaterialTheme.typography.bodySmall, color = muted,
                    textAlign = TextAlign.Center, modifier = Modifier.padding(top = 6.dp, bottom = 10.dp),
                )
                OutlinedButton(
                    onClick = {
                        app.omnichat.Analytics.upsellClicked(p.name.lowercase())
                        dismissSheet { Upsell.focus = tierName; openPlans() }
                    },
                    modifier = Modifier.fillMaxWidth().height(48.dp),
                    shape = RoundedCornerShape(12.dp),
                ) { Text(if (trial > 0) tr("Try it free") else tr("Buy a plan"), fontWeight = FontWeight.SemiBold) }
            } else {
                Button(
                    onClick = {
                        app.omnichat.Analytics.upsellClicked(p.name.lowercase())
                        dismissSheet { Upsell.focus = tierName; openPlans() }
                    },
                    modifier = Modifier.fillMaxWidth().height(48.dp),
                    shape = RoundedCornerShape(12.dp),
                    colors = ButtonDefaults.buttonColors(containerColor = accent),
                ) { Text(if (trial > 0) tr("Try it free") else tr("See the plans"), fontWeight = FontWeight.SemiBold) }
                if (free) TextButton(onClick = { dismissSheet { openInvite() } }, modifier = Modifier.padding(top = 4.dp)) {
                    Text(tr("Or get Premium free: invite friends"))
                }
            }
            TextButton(onClick = { dismissSheet() }, modifier = Modifier.padding(top = 4.dp)) { Text(tr("Not now"), color = MaterialTheme.colorScheme.onSurface) }
        }
    }
}

private fun money(cents: Long, currency: String): String = runCatching {
    val f = java.text.NumberFormat.getCurrencyInstance()
    f.currency = java.util.Currency.getInstance(currency.uppercase())
    f.format(cents / 100.0)
}.getOrDefault("%.2f %s".format(cents / 100.0, currency.uppercase()))
