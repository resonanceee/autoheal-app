package com.autoheal.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

class RecipesTest {
    private fun v(recipe: String, variant: String, match: String) = Recipes.parse(
        """{"recipe": "$recipe", "variant": "$variant", "match": $match, "verify": "wifi_enabled",
            "steps": [{"open": "wifi_settings"}, {"toggle": {"want": true, "role": "switch", "texts": {"*": ["Wi-Fi"]}}}, {"back": true}]}"""
    )

    private val pixel = Device("Google", "google", "Pixel 8", 36, "", "en")
    private val s23 = Device("samsung", "samsung", "SM-S911B", 35, "oneui 7.0", "it")
    private val redmi = Device("Xiaomi", "Redmi", "23090RA98G", 34, "hyperos OS1.0", "de")

    private val all = listOf(
        v("wifi_on", "aosp", "{}"),
        v("wifi_on", "samsung", """{"manufacturer": ["samsung"], "skin": ["oneui"]}"""),
        v("wifi_on", "samsung-s23", """{"manufacturer": ["samsung"], "model": ["SM-S91.*"]}"""),
        v("wifi_on", "xiaomi-old", """{"manufacturer": ["xiaomi"], "max_sdk": 30}"""),
        v("bluetooth_on", "aosp", "{}"),
    )

    @Test
    fun aospIsTheDefault() {
        assertEquals("aosp", Recipes.pick(all, "wifi_on", pixel)?.variant)
        // A brand variant for older Androids only: a newer phone of that brand gets AOSP.
        assertEquals("aosp", Recipes.pick(all, "wifi_on", redmi)?.variant)
    }

    @Test
    fun theMostSpecificVariantWins() {
        assertEquals("samsung-s23", Recipes.pick(all, "wifi_on", s23)?.variant)
        assertEquals("samsung", Recipes.pick(all, "wifi_on", s23.copy(model = "SM-A546B"))?.variant)
        // The skin must match too: a Samsung without One UI's property is not the One UI variant.
        assertEquals("aosp", Recipes.pick(all.filter { it.variant != "samsung-s23" }, "wifi_on", s23.copy(skin = ""))?.variant)
    }

    @Test
    fun matchFieldsAreCaseInsensitiveAndSkinsMatchTheirStart() {
        val m = org.json.JSONObject("""{"manufacturer": ["SAMSUNG"], "skin": ["oneui"], "min_sdk": 33}""")
        assertTrue(Recipes.fits(m, s23))
        assertFalse(Recipes.fits(m, s23.copy(sdk = 32)))
        assertFalse(Recipes.fits(m, pixel))
    }

    @Test
    fun noRecipeNoVariant() {
        assertNull(Recipes.pick(all, "airplane_off", pixel))
    }

    @Test
    fun stepsParse() {
        val s = all[0].steps
        assertEquals(listOf("open", "toggle", "back"), s.map { it.kind })
        assertEquals("wifi_settings", s[0].target)
        assertEquals("switch", s[1].selector?.role)
        assertEquals(listOf("Wi-Fi"), s[1].selector?.labels("en"))
    }

    /** Every recipe file shipped in assets parses, and every recipe has an AOSP default. */
    @Test
    fun shippedRecipesParseAndHaveADefault() {
        val files = File("src/main/assets/recipes").listFiles { f -> f.name.endsWith(".json") }.orEmpty()
        assertTrue("no recipe files found", files.isNotEmpty())
        val vs = files.map { Recipes.parse(it.readText()) }
        for (r in vs.map { it.recipe }.toSet()) {
            assertEquals("$r has no AOSP default", "aosp", Recipes.pick(vs, r, Device("x", "x", "x", 36, "", "en"))?.variant)
        }
    }
}
