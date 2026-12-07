package app.omnichat

import app.omnichat.engine.EngineApi

/** Builds without the Go engine (-Pengine=rust): everything runs on omnicore. */
object GoSide {
    const val PRESENT = false

    fun callTestLogging(): Boolean = false

    fun open(app: OmniApp, deliver: (String) -> Unit): EngineApi = error("this build has no Go engine")
}
