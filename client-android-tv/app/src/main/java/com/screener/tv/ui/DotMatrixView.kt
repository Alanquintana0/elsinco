package com.screener.tv.ui

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapShader
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Shader
import android.util.AttributeSet
import android.view.View
import kotlin.math.ceil

class DotMatrixView @JvmOverloads constructor(
    context: Context,
    attrs: AttributeSet? = null,
) : View(context, attrs) {

    private val bgColor = Color.parseColor("#0E0E10")
    private val dotPaint = Paint(Paint.ANTI_ALIAS_FLAG)

    init {
        val density = resources.displayMetrics.density
        val tileSize = ceil(24f * density).toInt().coerceAtLeast(1)
        val dotRadius = 1f * density

        val tile = Bitmap.createBitmap(tileSize, tileSize, Bitmap.Config.ARGB_8888)
        val tileCanvas = Canvas(tile)
        val circlePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            color = Color.argb(15, 255, 255, 255)
            style = Paint.Style.FILL
        }
        val center = tileSize / 2f
        tileCanvas.drawCircle(center, center, dotRadius, circlePaint)

        dotPaint.shader = BitmapShader(tile, Shader.TileMode.REPEAT, Shader.TileMode.REPEAT)
    }

    override fun onDraw(canvas: Canvas) {
        canvas.drawColor(bgColor)
        canvas.drawRect(0f, 0f, width.toFloat(), height.toFloat(), dotPaint)
    }
}
