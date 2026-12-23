package org.jetbrains.exposed.dao

import org.jetbrains.exposed.sql.Column
import org.jetbrains.exposed.sql.Table

<<<<<<< ours (the start of class IdTable)
abstract class IdTable<T:Any>(name: String=""): Table(name) {
||||||| base
abstract class IdTable<T:Any>(name: String): Table(name) {
=======
abstract class IdTable<T:Comparable<T>>(name: String): Table(name) {
>>>>>>> theirs
    abstract val id : Column<EntityID<T>>

}
