package io.github.xsobhi.breezerdp

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.shrinkVertically
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.unit.dp

/** What most people never need, one tap away. */
@Composable
fun Fold(name: String, open: Boolean, modifier: Modifier = Modifier, toggle: () -> Unit, content: @Composable ColumnScope.() -> Unit) = Column(modifier) {
    val state = stringResource(if (open) R.string.unfolded else R.string.folded)
    val turn = animateFloatAsState(if (open) 180f else 0f, quick(), label = "arrow")
    Row(
        Modifier.fillMaxWidth().clip(MaterialTheme.shapes.small).clickable(role = Role.Button, onClick = toggle)
            .semantics { stateDescription = state }.heightIn(min = 52.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(name, Modifier.weight(1f), style = MaterialTheme.typography.labelLarge)
        Icon(icon(R.drawable.ic_expand), null, Modifier.graphicsLayer { rotationZ = turn.value }, MaterialTheme.colorScheme.onSurfaceVariant)
    }
    AnimatedVisibility(open, enter = fadeIn(quick()) + expandVertically(quick()), exit = fadeOut(quick()) + shrinkVertically(quick())) {
        Column(content = content)
    }
}
