package app.omnichat

import android.app.PendingIntent
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.os.Build
import android.service.quicksettings.Tile
import android.service.quicksettings.TileService
import app.omnichat.ui.InboxMemory
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** The Quick Settings tiles: asked to read their state again when it changes in the app. */
object Tiles {
    fun refresh(context: Context) {
        for (c in listOf(GhostTileService::class.java, FocusTileService::class.java)) {
            runCatching { TileService.requestListeningState(context, ComponentName(context, c)) }
        }
    }
}

/** Opens Mosaik from a tile (the panel closes). */
private fun TileService.openApp() {
    val i = Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
    runCatching {
        if (Build.VERSION.SDK_INT >= 34) startActivityAndCollapse(PendingIntent.getActivity(this, 0, i, PendingIntent.FLAG_IMMUTABLE))
        else @Suppress("DEPRECATION") startActivityAndCollapse(i)
    }
}

private fun TileService.show(on: Boolean, label: String, subtitle: String, unavailable: Boolean = false) {
    val t = qsTile ?: return
    t.state = when {
        unavailable -> Tile.STATE_UNAVAILABLE
        on -> Tile.STATE_ACTIVE
        else -> Tile.STATE_INACTIVE
    }
    t.label = label
    t.subtitle = subtitle
    t.updateTile()
}

/** Ghost mode in one tap: on (as much of it as the plan allows) or off. */
class GhostTileService : TileService() {
    override fun onStartListening() {
        super.onStartListening()
        val app = OmniApp.instance
        app.scope.launch {
            val g = runCatching { Repo(app.core()).ghost() }.getOrNull()
            withContext(Dispatchers.Main) { show(g?.any == true, tr("Ghost mode"), if (g?.any == true) tr("On") else tr("Off")) }
        }
    }

    // From the lock screen, the phone is unlocked first: the tile changes what Mosaik tells
    // the networks, and whoever holds a locked phone shouldn't.
    override fun onClick() {
        super.onClick()
        if (isLocked) unlockAndRun { toggle() } else toggle()
    }

    private fun toggle() {
        val app = OmniApp.instance
        app.scope.launch {
            val core = app.core()
            // Read afresh: this may be the first thing the app does since it started.
            val level = runCatching { Premium.refresh(core) }.getOrElse { Premium.state.value }.level
            // No plan with ghost mode: the app says what it needs.
            if (level < Premium.PLUS) return@launch withContext(Dispatchers.Main) { openApp() }
            val repo = Repo(core)
            val cur = runCatching { repo.ghost() }.getOrNull() ?: return@launch
            // Plus hides reads and typing; the rest of ghost mode is Premium.
            val all = level >= Premium.PREMIUM
            val next = if (cur.any) Repo.Ghost(false, false, false, false, false) else Repo.Ghost(true, true, all, all, all)
            runCatching { repo.setGhost(next) }.onSuccess {
                Prefs.setReadReceipts(app, !next.read)
                Prefs.setTypingIndicator(app, !next.typing)
                Prefs.setStatusReceipts(app, !next.stories)
                InboxMemory.ghost.value = next.any
            }
            val now = runCatching { repo.ghost() }.getOrNull()
            withContext(Dispatchers.Main) { show(now?.any == true, tr("Ghost mode"), if (now?.any == true) tr("On") else tr("Off")) }
        }
    }
}

/** The last focus mode used, on or off in one tap. */
class FocusTileService : TileService() {
    override fun onStartListening() {
        super.onStartListening()
        update()
    }

    private fun update() {
        val on = Focus.active(this)
        val shown = on ?: Focus.last(this)
        when {
            shown == null -> show(false, tr("Focus"), tr("Create a mode in Mosaik"))
            else -> {
                show(on != null, shown.name.ifBlank { tr("Focus") }, if (on != null) tr("On") else tr("Off"))
            }
        }
    }

    override fun onClick() {
        super.onClick()
        if (isLocked) unlockAndRun { toggle() } else toggle()
    }

    private fun toggle() {
        if (Focus.modes(this).isEmpty()) return openApp()
        Focus.toggle(this)
        update()
    }
}
