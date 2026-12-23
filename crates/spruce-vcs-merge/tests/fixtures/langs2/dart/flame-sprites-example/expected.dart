import 'dart:math';

import 'package:flame/components/sprite_component.dart';
import 'package:flame/flame.dart';
import 'package:flame/game.dart';
import 'package:flame/extensions/vector2.dart';
import 'package:flutter/material.dart';

void main() async {
  WidgetsFlutterBinding.ensureInitialized();
  final Vector2 size = await Flame.util.initialDimensions();
  final game = MyGame(size);
  runApp(game.widget);
}

class MyGame extends BaseGame {
  MyGame(Vector2 screenSize) {
    size = screenSize;
  }

  @override
  Future<void> onLoad() async {
    final r = Random();
<<<<<<< ours (method onLoad)
    final image = await images.load('test.png');
    List.generate(500, (i) => SpriteComponent.square(32, image))
        .forEach((sprite) {
||||||| base
    List.generate(500, (i) => SpriteComponent.square(32, 'test.png'))
        .forEach((sprite) {
=======
    List.generate(
      500,
      (i) => SpriteComponent.fromImagePath(Vector2.all(32), 'test.png'),
    ).forEach((sprite) {
>>>>>>> theirs
      sprite.x = r.nextInt(size.x.toInt()).toDouble();
      sprite.y = r.nextInt(size.y.toInt()).toDouble();
      add(sprite);
    });
  }
}
