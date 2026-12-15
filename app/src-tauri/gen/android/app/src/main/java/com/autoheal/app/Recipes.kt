package com.autoheal.app

import org.json.JSONArray
import org.json.JSONObject

/**
 * "Do it for me" recipes as data (assets/recipes/<recipe>.<variant>.json, format in RECIPES.md). One file is one
 * variant of one recipe for the phones its `match` names; AOSP is the variant with an empty match. Adding a brand is
 * adding a file: this matcher and the runner (AutohealAccessibility) never change for it.
 *
 * Pure JVM code (org.json only), so the matcher is unit tested off the phone (RecipesTest).
 */
data class Device(val manufacturer: String, val brand: String, val model: String, val sdk: Int, val skin: String, val lang: String)

data class Selector(
    val ids: List<String>,
    /** Labels per language ("en", "it", ...) plus "*" for any language; matched against text and content description. */
    val texts: Map<String, List<String>>,
    /** "switch": the target is a checkable node (the label's own row is searched for it); "any": the node itself. */
    val role: String,
    /** Scroll the screen's list forward while the node isn't on screen. */
    val scroll: Boolean,
) {
    fun labels(lang: String): List<String> = (texts[lang].orEmpty() + texts["*"].orEmpty()).distinct()
}

data class Step(
    /** open | toggle | select | click | check | back */
    val kind: String,
    /** open: the screen (AutohealPlugin.intentFor). */
    val target: String = "",
    val selector: Selector? = null,
    /** toggle: the state wanted; no click when it already is. select: always wanted on. */
    val want: Boolean = true,
    val timeoutMs: Long = 4000,
    /** Not there (a confirmation only some phones ask): skipped, not a failure. */
    val optional: Boolean = false,
)

data class Variant(
    val recipe: String,
    val variant: String,
    val match: JSONObject,
    /** The platform check that says the recipe worked (AutohealPlugin.verify): never the tap itself. "steps": no
     *  platform API reads it back (another app's background restriction), so its toggle or select step's state, read
     *  again from the screen after the tap, is the check. */
    val verify: String,
    val steps: List<Step>,
)

object Recipes {
    fun parse(text: String): Variant {
        val o = JSONObject(text)
        val steps = o.getJSONArray("steps")
        return Variant(
            recipe = o.getString("recipe"),
            variant = o.getString("variant"),
            match = o.optJSONObject("match") ?: JSONObject(),
            verify = o.getString("verify"),
            steps = (0 until steps.length()).map { step(steps.getJSONObject(it)) },
        )
    }

    private fun step(o: JSONObject): Step {
        val kind = o.keys().asSequence().first { it in setOf("open", "toggle", "select", "click", "check", "back") }
        val sel = (o.opt(kind) as? JSONObject)?.let { selector(it) }
        return Step(
            kind = kind,
            target = if (kind == "open") o.getString("open") else "",
            selector = sel,
            want = o.optJSONObject(kind)?.optBoolean("want", true) ?: true,
            timeoutMs = o.optLong("timeout_ms", 4000),
            optional = o.optBoolean("optional", false),
        )
    }

    private fun selector(o: JSONObject): Selector {
        val texts = mutableMapOf<String, List<String>>()
        o.optJSONObject("texts")?.let { t -> t.keys().forEach { k -> texts[k] = strings(t.getJSONArray(k)) } }
        return Selector(
            ids = o.optJSONArray("ids")?.let { strings(it) }.orEmpty(),
            texts = texts,
            role = o.optString("role", "any"),
            scroll = o.optBoolean("scroll", false),
        )
    }

    private fun strings(a: JSONArray) = (0 until a.length()).map { a.getString(it) }

    /**
     * Whether `match` fits the phone. Fields (all optional, all must hold): manufacturer / brand / skin: lists, case
     * insensitive, a skin entry matches its start ("oneui" fits "oneui 7.0"); model: list of regexes; min_sdk / max_sdk.
     */
    fun fits(match: JSONObject, d: Device): Boolean {
        fun list(k: String) = match.optJSONArray(k)?.let { strings(it) }.orEmpty()
        fun anyOf(k: String, v: String) = list(k).isEmpty() || list(k).any { it.equals(v, ignoreCase = true) }
        val skins = list("skin")
        val models = list("model")
        return anyOf("manufacturer", d.manufacturer) &&
            anyOf("brand", d.brand) &&
            (skins.isEmpty() || skins.any { d.skin.startsWith(it, ignoreCase = true) }) &&
            (models.isEmpty() || models.any { Regex(it, RegexOption.IGNORE_CASE).matches(d.model) }) &&
            d.sdk >= match.optInt("min_sdk", 0) &&
            d.sdk <= match.optInt("max_sdk", Int.MAX_VALUE)
    }

    /** The more a match names, the more it fits this phone: a model beats a skin beats a brand; the AOSP default is 0. */
    fun specificity(match: JSONObject): Int =
        (if (match.has("model")) 8 else 0) + (if (match.has("skin")) 4 else 0) +
            (if (match.has("manufacturer") || match.has("brand")) 2 else 0) +
            (if (match.has("min_sdk") || match.has("max_sdk")) 1 else 0)

    /** The variant of `recipe` for this phone: the most specific one that fits; null: none (no AOSP file either). */
    fun pick(all: List<Variant>, recipe: String, d: Device): Variant? =
        all.filter { it.recipe == recipe && fits(it.match, d) }.maxByOrNull { specificity(it.match) }
}
