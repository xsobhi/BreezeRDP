package io.github.xsobhi.breezerdp

import android.view.View
import android.view.Window
import androidx.annotation.DrawableRes
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.FilterChipDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.LocalTextStyle
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.painter.Painter
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextDirection
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.DialogWindowProvider
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import kotlinx.coroutines.launch

@Composable
fun icon(@DrawableRes id: Int): Painter = painterResource(id)

/** The one thing to do here. */
@Composable
fun MainButton(text: String, modifier: Modifier = Modifier, enabled: Boolean = true, click: () -> Unit) =
    // The blue of the icon, by day and by night.
    Button(click, modifier.heightIn(min = 52.dp), enabled, MaterialTheme.shapes.medium, ButtonDefaults.buttonColors(Brand, Color.White)) {
        Text(text, textAlign = TextAlign.Center)
    }

@Composable
fun QuietButton(text: String, modifier: Modifier = Modifier, color: Color = MaterialTheme.colorScheme.primary, click: () -> Unit) =
    TextButton(
        click, modifier.heightIn(min = 52.dp), shape = MaterialTheme.shapes.medium,
        colors = ButtonDefaults.textButtonColors(contentColor = color),
    ) { Text(text, textAlign = TextAlign.Center) }

@Composable
fun SideButton(
    text: String, modifier: Modifier = Modifier, enabled: Boolean = true, @DrawableRes icon: Int? = null,
    color: Color = MaterialTheme.colorScheme.onSurface, click: () -> Unit,
) = OutlinedButton(
    click, modifier.heightIn(min = 52.dp), enabled, MaterialTheme.shapes.medium,
    ButtonDefaults.outlinedButtonColors(contentColor = color),
    border = BorderStroke(1.dp, MaterialTheme.colorScheme.outline),
    contentPadding = PaddingValues(horizontal = 16.dp, vertical = 8.dp),
) {
    if (icon != null) Icon(icon(icon), null, Modifier.padding(end = 10.dp))
    Text(text, textAlign = TextAlign.Center)
}

/**
 * A sheet from the bottom. [immersive]: the system bars stay away, as over the
 * desktop. The content gets a way to slide the sheet out before it goes on.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun Sheet(immersive: Boolean, close: () -> Unit, content: @Composable ColumnScope.(leave: (then: () -> Unit) -> Unit) -> Unit) {
    val state = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    val scope = rememberCoroutineScope()
    val leave = { then: () -> Unit -> scope.launch { state.hide(); then() }; Unit }
    ModalBottomSheet(close, sheetState = state) {
        val view = LocalView.current
        if (immersive) SideEffect { (view.parent as? DialogWindowProvider)?.window?.let { hideBars(it, view, true) } }
        Column(
            Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(start = 24.dp, end = 24.dp, bottom = 20.dp),
        ) { content(leave) }
    }
}

fun hideBars(window: Window, view: View, hide: Boolean) = WindowCompat.getInsetsController(window, view).run {
    systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
    if (hide) hide(WindowInsetsCompat.Type.systemBars()) else show(WindowInsetsCompat.Type.systemBars())
}

@Composable
fun Title(text: String, modifier: Modifier = Modifier) =
    Text(text, modifier.semantics { heading() }, style = MaterialTheme.typography.titleLarge)

@Composable
fun Label(text: String, modifier: Modifier = Modifier) = Text(
    text, modifier.padding(top = 20.dp, bottom = 8.dp),
    color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.labelMedium,
)

/** One line of text with its mistake, if any, below it. Addresses and names of accounts run left to right in every language. */
@Composable
fun Field(
    value: String, change: (String) -> Unit, label: String, modifier: Modifier = Modifier, wrong: String? = null, help: String? = null,
    options: KeyboardOptions = KeyboardOptions.Default, actions: KeyboardActions = KeyboardActions.Default, plain: Boolean = true,
    look: VisualTransformation = VisualTransformation.None, trailing: @Composable (() -> Unit)? = null,
) = OutlinedTextField(
    value, change, modifier.fillMaxWidth(), singleLine = true, isError = wrong != null, label = { Text(label) },
    textStyle = if (plain) LocalTextStyle.current.copy(textDirection = TextDirection.Ltr) else LocalTextStyle.current,
    supportingText = (wrong ?: help)?.let { { Text(it) } }, keyboardOptions = options, keyboardActions = actions,
    visualTransformation = look, trailingIcon = trailing, shape = MaterialTheme.shapes.medium,
)

/** One of a few, side by side; with large type in as many lines as they need. */
@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
fun Choice(names: List<String>, chosen: Int, modifier: Modifier = Modifier, choose: (Int) -> Unit) {
    val colors = MaterialTheme.colorScheme
    if (LocalDensity.current.fontScale > 1.3f) return FlowRow(modifier.fillMaxWidth().selectableGroup(), Arrangement.spacedBy(8.dp), Arrangement.spacedBy(8.dp)) {
        names.forEachIndexed { i, name ->
            FilterChip(
                i == chosen, { choose(i) }, { Text(name, style = MaterialTheme.typography.labelLarge) }, Modifier.heightIn(min = 48.dp),
                colors = FilterChipDefaults.filterChipColors(
                    selectedContainerColor = colors.primaryContainer, selectedLabelColor = colors.onPrimaryContainer, labelColor = colors.onSurface,
                ),
            )
        }
    }
    SingleChoiceSegmentedButtonRow(modifier.fillMaxWidth()) {
        names.forEachIndexed { i, name ->
            SegmentedButton(
                i == chosen, { choose(i) }, SegmentedButtonDefaults.itemShape(i, names.size, MaterialTheme.shapes.medium),
                Modifier.heightIn(min = 48.dp), icon = {},
                colors = SegmentedButtonDefaults.colors(
                    activeContainerColor = colors.primaryContainer, activeContentColor = colors.onPrimaryContainer,
                    inactiveContainerColor = Color.Transparent, inactiveContentColor = colors.onSurface,
                    activeBorderColor = colors.outline, inactiveBorderColor = colors.outline,
                ),
            ) { Text(name, maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.labelLarge) }
        }
    }
}

/** Two texts at the two ends of a line, or below each other where they do not fit. */
@Composable
fun Fact(name: String, value: String) = Row(Modifier.fillMaxWidth().padding(vertical = 6.dp), verticalAlignment = Alignment.Top) {
    Text(name, Modifier.width(112.dp), color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodyMedium)
    Text(value, Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
}
